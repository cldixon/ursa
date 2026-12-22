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
  airports (`haversine`, mean Earth radius 6371.0088 km). `airlines` counts
  the airlines selling the route and `carriers` lists their codes;
  `operators` and `operated_by` do the same without codeshares.

| File | Columns |
|---|---|
| `nodes.parquet` | `id` (BIGINT, the source's airport id), `code` (IATA, else ICAO), `name`, `city`, `country`, `lat`, `lon`; on T-100, airports with freight routes only too |
| `edges.parquet` | `src`, `dst`, `airlines`, `carriers`, `operators`, `operated_by`, `distance_km`, `passengers`, `seats` (the last two NULL in the sample; T-100 only) |
| `freight.parquet` | `src`, `dst`, `freight` (pounds, every service class), `belly_freight` (the part on scheduled passenger flights); T-100 only, empty in the sample |
| `monthly.parquet` | `src`, `dst`, `year`, `month`, `passengers`, `seats`: the passenger routes month by month; T-100 only, empty in the sample |
| `eas.csv` | `code`, `state`, `community`, `annual_subsidy_usd`, `carrier`, `hubs`: DOT's Essential Air Service communities (see "Data and licence"); the same file in both sizes |

**The edges are an aggregation.** `routes.dat` has one row per airline per
route, so a graph of airports needs a `GROUP BY` first: one edge per airport
pair and direction, with the airlines counted. That's plain SQL, in
[`prep_sample.sql`](prep_sample.sql), and `prep.py` only runs it with Ursa and
writes `PROVENANCE.md`. The same SQL over the raw files can feed the graph
directly, with no Parquet in between: see "From the raw files" below.

**Codeshares.** 22% of route rows are codeshares: an airline selling a seat on
a flight another airline operates (KLM sells 830 routes in this data, and
flies 210 of them). `airlines` counts them, which is right for "how many ways
can I buy this trip". For "which airline flies where", queries 11 and 12 use
`operators` and `operated_by`. 3,054 routes have only codeshare rows
(`operators` = 0).

`prep_sample.sql` leaves out routes with stops (11), routes whose airport is
not in `airports.dat` (571) and one self-loop; `sample/PROVENANCE.md` has the
counts. The queries name airports by `code`, so they run on any size.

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
| `08-weighted-hubs.sql` | PageRank with each route weighted by its airlines, beside the unweighted rank |
| `09-one-way-routes.sql` | Which routes are flown one way only, and which airports have most of them? |
| `10-network-shape.sql` | The network in one row: size, density, components, exact diameter, average trip, average clustering |
| `11-hub-and-spoke.sql` | For each of the biggest airlines: how many airports, its busiest, and what share of its routes touch it |
| `12-single-carrier.sql` | Which airports depend on one airline for most of their routes? |
| `13-country-network.sql` | The country graph: which countries are the crossroads of international travel? |
| `14-route-map.sql` | Map positions and a force-directed layout (`layout_fr`) of every airport, for drawing (not checked) |
| `15-worst-closure.sql` | Which single airport's closure would strand the most others? |
| `16-freight-hubs.sql` | The freight network's hubs (PageRank by pounds of freight), beside their passenger rank (T-100 only) |
| `17-freight-only.sql` | How much of the freight network has no passenger service, and how much freight rides in passenger planes (T-100 only) |
| `18-stranded-passengers.sql` | Which airport's closure strands the most passengers (`articulation_points` with `values =>`) |
| `19-stranded-towns.sql` | For the five worst of those, which towns are cut off (`connected_components` once per hub, in a `LATERAL` join) |
| `20-monthly-network.sql` | Month by month: airports, routes, passengers and the top five by PageRank on that month's graph (T-100 only) |
| `21-seasonal-swings.sql` | Which airports rise and fall with the seasons (best and worst monthly rank; T-100 only) |
| `22-seasonal-routes.sql` | The busiest routes flown in fewer than 12 of the months (T-100 only) |
| `23-year-over-year.sql` | The same months a year apart: routes that appeared and disappeared, and passengers (T-100 only) |
| `24-new-and-gone-routes.sql` | The busiest of those routes each way (T-100 only) |
| `25-freight-regions.sql` | Louvain on the freight network: its regions and what anchors them (T-100 only) |
| `26-eas-stranded.sql` | Which single closures cut off Essential Air Service towns, and the subsidy those routes carry |

`setup.sql` defines five graphs, each a view and a `CREATE PROPERTY GRAPH`:

- `flights`: airports and routes (the passenger network). `airports` is the
  airports with a route; `all_airports` adds the freight-only ones.
- `flights_without_den`: the same tables with Denver and its routes filtered
  out by views, for `06-denver-reach.sql`: `hop` is a traversal, and
  traversals take no `exclude =>` yet. `05-denver-stranded.sql` needs no
  second graph: `connected_components(flights, exclude => …)` leaves Denver
  and its routes out for that one call.
- `country_flights`: countries, and an edge per pair of countries with a
  route between them, weighted by how many. Built by a `GROUP BY` over the
  routes joined to their airports' countries.
- `freight`: airports and an edge per airport pair with freight flown,
  weighted by pounds (`freight.parquet`; empty in the sample).
- `monthly`: airports and an edge per airport pair and month
  (`monthly.parquet`; empty in the sample). A query takes one month's graph
  in a `LATERAL` call per month: the other months' edges weighted 0, and the
  airports with no route that month left out with `exclude =>`. On February
  2026 this gives exactly the PageRank of a graph built from that month alone.

and the view `eas`, the Essential Air Service communities.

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
- **The worst closure.** Denver is not it. Closing Anchorage strands 87
  airports, Papeete 26, Bogotá 24 and Yellowknife 19; Denver ties Bethel for
  fifth with 18. One call, `articulation_points(flights)`, checks every
  airport at once.
- **Regions.** Louvain finds the regions you would draw by hand: North America
  around Atlanta (694 airports), Europe around Frankfurt, China and East Asia
  around Beijing, South America around São Paulo, Oceania around Sydney, the
  former Soviet Union around Moscow, plus northern Canada and Alaska apart.
  These are regions, not airline alliances: OpenFlights has no alliance data.
- **Weighted hubs.** Counting each route once per airline changes the ranking:
  Los Angeles goes from 13th to 3rd, London Heathrow from 17th to 6th and
  Singapore from 21st to 8th. Their routes are the ones several airlines fly.
  Atlanta stays first.
- **One way only.** 821 of the 37,123 routes have no return route in the
  data. Amsterdam has the most (33).
- **Shape.** 7 components. A trip between two airports that are connected at
  all takes 4.0 flights on average, and the longest takes 13 (the exact
  diameter).
  Average clustering is 0.49: two airports with a route to the same airport
  often have a route to each other.
- **Hub and spoke against point to point.** Turkish Airlines has 81% of its
  routes at Istanbul, Air China 33% at Beijing and Delta 29% at Atlanta.
  Ryanair has the most routes (2,484) and only 10% at its busiest airport,
  Stansted; Southwest has 11% at Chicago Midway.
- **One airline's airports.** At Rome Ciampino every route is flown by one
  airline; at Bergamo and Charleroi 99%, at Beauvais 98%, at Stansted 90%. These are
  low-cost bases, where a single airline's decision changes the whole airport.
- **Countries.** The United States has the highest PageRank on the country
  graph and the highest betweenness. France has the most partner countries
  (115) and the second-highest betweenness, ahead of the United Kingdom, which
  ranks second by PageRank.

## Run it

```bash
cargo build --release -p ursa-cli                       # or a released ursa on the PATH
python3 usecases/airlines/run.py --size sample          # every query, checked against expected/
python3 usecases/airlines/fetch.py                      # rebuild the sample from the sources
python3 usecases/airlines/prep.py --size sample        # runs prep_sample.sql with ursa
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
| `mid` | BTS T-100 Domestic Segment, the latest 12 months, about 10 MB | `<cache>/mid`, from data.ursagraph.dev |
| `full` | none: OpenFlights is the sample, T-100 for a year is `mid` | |

### `mid`: BTS T-100 Domestic Segment

T-100 Domestic Segment is every carrier's monthly departures, seats and
passengers per US domestic airport pair: the weighted, business-grade version
of this graph. `transtats.bts.gov` needs a browser download, so the files are
mirrored on the public datasets bucket (see "Data on data.ursagraph.dev"
below), one Parquet file per month.

```bash
python3 usecases/airlines/fetch.py                  # OpenFlights + the latest 12 T-100 months
python3 usecases/airlines/prep.py --size mid        # runs prep_mid.sql
python3 usecases/airlines/run.py --size mid --report
```

`fetch.py --months all` (or `--months 2026-01,2026-02`) picks other months.
`prep_mid.sql` keeps scheduled passenger service (`service_class = 'F'`) with
passengers carried, sums passengers and seats per airport pair over the
months, and joins the airports to OpenFlights' US airports by code for their
ids, names and coordinates. The airports OpenFlights doesn't have (small
Alaskan strips and seaplane bases, mostly) get ids from 100,000,000 up and no
coordinates. An airport whose code changed inside the window is one airport
under its newest code: [`code_changes.csv`](code_changes.csv) lists them, so
far only Palm Beach International, PBI until July 2026 and DJT from August.
(Looking for others, a code that ends and another that starts in the same
city a month later, finds only small fields with a month or two of charter
flights.) On all 15 published months (2025-07 to 2026-09): 734 airports,
15,300 routes, 1.06 billion passengers. `prep_mid.sql` also writes
`monthly.parquet`, the same passenger rows by month, and copies `eas.csv`.

`prep.py --size mid --from-r2` reads the months straight from R2 instead of
the cache, and `run.py --size mid --data https://data.ursagraph.dev/usecases/airlines/v1/mid`
runs every query on the prepared graph where it is published. Same answers
either way; the time is all round trips (URSA-156, URSA-157):

| | From R2 | Local |
|---|---|---|
| `prep.py --size mid`, 15 months | 12.4 s | 0.6 s |
| Each of the 15 queries | 2.1 to 3.5 s | 0.04 to 0.14 s |

Reports: [local](reports/2026-12-14-cloud-4cpu-16gb-mid-0.16.0-dev.md),
[R2](reports/2026-12-14-cloud-4cpu-16gb-mid-r2-0.16.0-dev.md).
It is a US domestic graph, so queries 03 and 04 (Ushuaia to Svalbard) return
no rows; the Denver and Anchorage questions are the interesting ones there.

What the mid size says, on all 15 months (queries 16 to 28, the second
airlines study, URSA-159):

- **Freight has its own hubs.** By PageRank on pounds of freight, Memphis
  (FedEx) and Louisville (UPS) lead; they rank 91st and 96th for passengers.
  Anchorage is third for freight and sixth for passengers, the only airport
  near the top of both. Then Cincinnati (Amazon, DHL) and Indianapolis.
- **Most freight never meets a passenger.** Of 10,928 freight routes, 3,129
  have no passenger service, and they carry 37.1% of the freight; 186
  airports have freight routes only. Passenger planes' holds carry 5.2% of it.
- **Closures, in passengers.** Closing Denver strands 13 towns where 215,835
  passengers boarded over the 15 months (Alliance, North Platte, Dodge City,
  Gillette and nine more); Anchorage 15 towns and 156,256; Guam 3 (Saipan,
  Tinian, Rota) and 125,749; Seattle only 2, Wenatchee and Walla Walla, but
  100,418; O'Hare 8 and 97,003.
- **Freight regions are carriers, not places.** Louvain on the freight
  network finds UPS's network (Anchorage, Louisville, Miami: 34% of the
  freight), FedEx's (Memphis, Indianapolis, Newark: 29%), Amazon's and DHL's
  (Cincinnati, Rockford, Houston: 26%) and the West Coast (Ontario, Los
  Angeles, Oakland: 11%), where the passenger network's regions are
  geographic (07-regions).
- **Subsidised towns that hang on one hub.** 182 of DOT's 184 Essential Air
  Service communities are in the network, and 53 of them are cut off by a
  single closure; their routes carry $200 million of the $713 million a year
  in contracts. Denver strands the most: 9 EAS towns, $55 million a year
  (Alliance, Alamosa, Chadron, Dodge City, Devils Lake, Hays, North Platte,
  Liberal, McCook). Then Anchorage 7, Boston 6 ($30 million), Billings 5,
  O'Hare and Minneapolis 4 each.
- **The core holds all year; the edge moves.** Denver has the highest
  PageRank in every one of the 15 months, and the same five airports fill
  the top five every month. Routes fall from 9,304 in July 2025 to 8,000 in
  February 2026 and come back to 9,323 in July 2026. Florida rises in winter
  (Fort Myers 66th in August, 35th in February; Palm Beach 73rd to 46th;
  Miami 28th to 15th), as do San Juan, Maui and Honolulu.
- **Seasonal routes.** The busiest routes flown in fewer than 12 months are
  winter runs to Palm Springs from O'Hare and Minneapolis and summer runs to
  Bangor from O'Hare and Charlotte.
- **A year on.** Comparing July to September 2025 with July to September
  2026: 2,164 routes appeared and 1,894 disappeared, of about 10,500, and
  passengers fell 1.6% (221.9 million to 218.3 million). Wichita to Midway
  and Little Rock to Nashville are the busiest new pairs; Dallas Love Field
  to O'Hare the busiest gone. Without `code_changes.csv`, Palm Beach's
  renamed routes would top the "appeared" list.
- **New York to the Bay Area, in seats.** Max flow from JFK, LaGuardia and
  Newark to San Francisco, Oakland and San Jose, each route's capacity its
  seats a month (27-nyc-bay-seats): 172,592 nonstop, 1,770,799 with at most
  one stop (`max_steps => 2`) and 2,902,278 with any number, which is about
  every seat into the Bay Area. The one-stop seats connect mostly in Los
  Angeles, Denver, O'Hare and Las Vegas (28-nyc-bay-connections). T-100 has
  no itineraries, so these are seats that fly, an upper bound.

The blog draft for this study is [`post-t100.md`](post-t100.md); `post.md` is
the OpenFlights one.

### Data on data.ursagraph.dev

Everything this use case reads is public at
`https://data.ursagraph.dev/usecases/airlines/v1/` (R2 bucket
`ursa-datasets`), with [`manifest.json`](https://data.ursagraph.dev/usecases/airlines/v1/manifest.json)
listing each file's size, SHA-256, source and licence:

| Path | What |
|---|---|
| `openflights/{airports,airlines,routes}.dat` | OpenFlights at 2e38b7b, as downloaded |
| `t100/raw/db28seg.dd.wac.YYYYMM.YYYYMM.asc` | T-100 Domestic Segment exports, as downloaded from BTS |
| `t100/segment/year=YYYY/month=MM/data.parquet` | the same rows, one file per month, named columns ([`t100_segment.sql`](t100_segment.sql)) |
| `mid/{nodes,edges,freight,monthly}.parquet`, `mid/eas.csv` | the prepared T-100 graph over every published month |
| `sample/{nodes,edges}.parquet` | the prepared OpenFlights graph, as in `sample/` |

Ursa reads them where they are, with nothing downloaded:
[`remote.sql`](remote.sql) builds the T-100 graph from the twelve monthly
files and ranks the airports by passenger-weighted PageRank and betweenness
(`ursa -f usecases/airlines/remote.sql`, about 14 s, nearly all of it HTTPS).
The `.asc` export is pipe-delimited with no header; `t100_segment.sql` names
its 28 fields. `year` and `month` are the Hive-style directories, not columns:
a directory or glob read (`s3://`, or local after `fetch.py`) adds them, a
list of HTTPS URLs doesn't yet (URSA-155).

To add months: download more `db28seg*.asc` files from BTS into
`<cache>/raw/t100/` and run `python3 usecases/airlines/publish.py` (it needs
`CLOUDFLARE_API_TOKEN` with R2 write access). It rebuilds every month's
Parquet file, a month in a newer export replacing the same month in an older
one, and uploads only the files whose SHA-256 changed, then the manifest.

## Compared with NetworkX and igraph

`compare/compare.py` answers eleven of the questions with each library and
checks every answer against Ursa's. On the sample all agree: degree, trip
lengths and the stranded airports exactly; PageRank (plain, weighted, and on
the country graph), betweenness (airports and countries), kilometres and the
network's shape (components, density, exact diameter, average trip, average
clustering) to the tolerances in `compare.py`; Louvain partitions within 0.02
of Ursa's modularity. Times are in
[`reports/2026-12-12-cloud-4cpu-16gb-sample-0.16.0-dev-compare.md`](reports/2026-12-12-cloud-4cpu-16gb-sample-0.16.0-dev-compare.md).

Library quirks, and how `compare/cell.py` handles them:

- **Clocks.** Ursa's time is its whole process: start, read both Parquet
  files, build the graph, answer. The libraries' "end to end" is read plus
  build plus kernel inside an already started Python with the libraries
  imported; `results.json` also has `process_s`, the whole process, which adds
  0.15 to 0.3 s of interpreter start and imports.
- **PageRank.** NetworkX stops when the L1 change is below `n * tol`, Ursa
  below `tol`. At NetworkX's default `tol` (1e-6) its stop leaves scores up to
  0.9% from the converged ones here, enough to swap Beijing and Singapore in
  the weighted top 10, so the comparison gives NetworkX `tol / n`, the same
  stop as Ursa's. The queries ask Ursa for `tol => 1e-12`, fully converged.
  igraph solves exactly (PRPACK).
- **Shape.** Diameter and average trip length are over the ordered pairs of
  airports with a path between them, following routes in their direction.
  Clustering is on the routes as an undirected simple graph, 0 for an airport
  with fewer than two neighbours. Ursa's `diameter` is exact by default at
  this size (it was a lower bound, 12 against the true 13, before URSA-132).
- **Degree.** Ursa's `direction => 'both'` counts in- and out-routes, as
  NetworkX's `DiGraph.degree` and igraph's `degree(mode="all")` do.
- **Betweenness.** All three: directed, unnormalised, endpoints not counted.
- **Louvain.** Ursa runs it on the routes as undirected. NetworkX gets
  `to_undirected()`, igraph `as_undirected(mode="collapse")`. All are
  randomised, so the partitions differ; modularity is compared, on the same
  undirected simple graph.
- **Closing Denver.** NetworkX takes a subgraph view; igraph deletes the
  vertex, which renumbers the rest, so `cell.py` maps the indices back.

## From the raw files: what it takes to get an answer

The comparison above starts from the prepared Parquet files. The other way to
compare is the analyst's: start from the raw files, and count what it takes to
reach a graph answer. `compare/from_raw/` does one task three ways, from
`airports.dat` and `routes.dat` to two answers: the ten airports with the
highest PageRank, each route weighted by its airlines; and the airports
stranded when Denver closes.

- [`ursa.sql`](compare/from_raw/ursa.sql): `read_csv`, a `GROUP BY` for the
  weights, `CREATE PROPERTY GRAPH`, two queries. One language, one process.
- [`networkx_pandas.py`](compare/from_raw/networkx_pandas.py) and
  [`igraph_pandas.py`](compare/from_raw/igraph_pandas.py): pandas to read and
  aggregate, then a conversion into the library's graph, then its algorithms,
  then back to Python lists.

`compare/from_raw/dx.py` counts the lines and handoffs (each place the data
changes form: DataFrame to graph, graph to dict, and so on, marked
`# handoff:` in the scripts), runs each one cold five times and checks that
the answers agree. From
[`reports/2026-12-12-cloud-4cpu-16gb-raw-0.16.0-dev-dx.md`](reports/2026-12-12-cloud-4cpu-16gb-raw-0.16.0-dev-dx.md):

| | Ursa | pandas + NetworkX | pandas + igraph |
|---|---|---|---|
| Install | one binary | pandas, networkx, scipy | pandas, igraph |
| Lines (no blanks or comments) | 30 | 23 | 23 |
| Handoffs | 0 | 3 | 3 |
| Time to answer, s (whole process, cold) | 0.15 | 0.80 | 0.53 |
| Peak RSS, MB | 95 | 149 | 127 |

Ursa's version was longer, not shorter, and it's worth saying why. `read_csv`
has no `nullstr` (URSA-35), so `\N` is filtered by hand; and closing Denver
took a view and a second graph, where NetworkX takes `G.subgraph(...)`.
Since URSA-131 it takes `exclude => 'DEN'` in the call, and `ursa.sql` is 27
lines with the same answers (the table above is the report's, measured
before). What Ursa saves is the handoffs: no DataFrame, no conversion into
a graph object, no mapping of node indices back to codes. The aggregation and
the graph analysis are the same SQL.

```bash
python3 usecases/airlines/fetch.py                   # the raw files, into the cache
python3 usecases/airlines/compare/from_raw/dx.py --raw ~/.cache/ursa-usecases/airlines/raw \
    --python .venv/bin/python --out /tmp/airlines-dx
```

## What Ursa can't do yet

Questions an airline network analyst would ask next, that Ursa can't answer
today. Each has an issue:

- **Single-airline routing** ("where can I go from Denver on United alone?"):
  a condition on a quantified edge isn't supported yet (URSA-34).
- **Capacity beyond two stops**: `max_flow` takes `max_steps => 1`, `2` or
  `3` (nonstop, one-stop and two-stop capacity, URSA-164), but not four
  hops or more yet.
- **Edge betweenness**: which routes carry the most shortest trips (the rest of
  URSA-129).
- **Reading the raw files**: `read_csv` has no `nullstr` (URSA-35), names
  headerless columns `column_1` where DuckDB has `column0` (URSA-133).

Found here and fixed since in 0.16.0-dev: what-if sweeps, a graph function
in a `LATERAL` join running once per airport, with `exclude =>` on the
traversals too (URSA-131); `stranded_weight` in `articulation_points`, the
passengers a closure strands (URSA-163); flows between sets of airports and
within a hop limit (URSA-164); closeness now has the
Wasserman–Faust scaling and a `harmonic` companion (URSA-127); `distances`
gives kilometres from one airport to all others (URSA-128);
`articulation_points`, `bridges` and `core_number` (URSA-129, used by
`15-worst-closure`); PageRank's and the diameter's defaults no longer stop
early without a notice (URSA-132); `haversine(lat1, lon1, lat2, lon2)` gives
the great-circle distance in kilometres, so `prep_sample.sql` no longer
writes the formula out (URSA-134).

## Data and licence

OpenFlights' airport, airline and route databases are under the
[Open Database License (ODbL) 1.0](https://opendatacommons.org/licenses/odbl/1-0/),
their contents under the Database Contents License 1.0
([`data/LICENSE`](https://github.com/jpatokal/openflights/blob/master/data/LICENSE)
in `jpatokal/openflights`). The committed sample is a derived database of them
and is under the ODbL 1.0 too, with attribution in `sample/PROVENANCE.md`. The
code here is under the repository's licences. Airports and airlines are not
personal data. BTS T-100 is a US government work in the public domain.
`eas.csv` is from the US Department of Transportation's
[Essential Air Service status reports](https://www.transportation.gov/office-policy/aviation-policy/essential-air-service-reports),
November 2026 (the 48 states, Hawaii and Puerto Rico, and Alaska), also a US
government work: one row per community and airport code, the passenger
contract's annual subsidy as of 1 November 2026. The separate freighter
contracts for five Alaskan towns are left out. transportation.gov turns away
cloud downloads, so it was read in a desktop browser and committed here.
