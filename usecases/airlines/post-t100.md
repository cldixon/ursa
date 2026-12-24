---
title: "Two networks in one sky: passengers, freight and the towns that hang on one hub"
description: "Fifteen months of every US domestic flight as graphs in Ursa SQL: the freight hubs passengers never see, the towns a single closure cuts off, and how the network breathes from summer to winter."
usecase: airlines
date: 2026-12-18
draft: true
tags: [transport, centrality, max flow]
---

The plane you board and the parcel you ordered fly on different networks.
They share a sky and some of the same airports, but not the same hubs. And
at the edges of both, small towns hang on a single route to a single
airport: close that airport and they are off the map.

Our [first airlines post](post.md) asked which airports hold the world's
route network together, using OpenFlights' 2014 routes. This one uses the
data airlines and regulators use: the US Bureau of Transportation
Statistics' **T-100 Domestic Segment**, every carrier's monthly departures,
seats, passengers and pounds of freight on every US domestic airport pair.
Fifteen months of it, July 2025 to September 2026, with Ursa SQL.

## The data

T-100 is a public-domain US government dataset, but BTS only serves it
through a browser download. So we mirrored the files on
[data.ursagraph.dev](https://data.ursagraph.dev/usecases/airlines/v1/manifest.json),
one Parquet file per month, and Ursa reads them where they are. HTTPS can't
list a directory, so the months are named, and the `year=`/`month=` folders
become columns:

```sql
CREATE VIEW segments AS
  SELECT * FROM read_parquet([
    'https://data.ursagraph.dev/usecases/airlines/v1/t100/segment/year=2025/month=07/data.parquet',
    'https://data.ursagraph.dev/usecases/airlines/v1/t100/segment/year=2025/month=08/data.parquet',
    -- ... one line per month, to September 2026
  ]);
```

A row is one carrier on one airport pair in one month. Before there is a
graph there is a `GROUP BY`: scheduled passenger service (`service_class =
'F'`) summed per airport pair gives the passenger network, **734 airports and
15,300 routes carrying 1.06 billion passengers**. Every service class with
freight on board, summed in pounds, gives the freight network: 10,928 routes.
Each becomes a property graph, and from there every question is a query.

One catch before any of it works. Palm Beach International changed its code
from PBI to DJT in August 2026. To a graph that is one airport closing and a
new one opening, with all the same routes. A one-row crosswalk,
`code_changes.csv`, maps the old code to the new one before anything is
summed. We looked for other renames (a code that ends and another that starts
in the same city a month later) and found only small charter fields.

## Two networks

Rank both networks by weighted PageRank, each route weighted by what it
carries, and they disagree almost completely:

| Freight rank | Airport | Freight PageRank | Passenger rank |
|---:|---|---:|---:|
| 1 | Memphis (FedEx) | 0.075 | 91 |
| 2 | Louisville (UPS) | 0.067 | 96 |
| 3 | Anchorage | 0.035 | 6 |
| 4 | Cincinnati (Amazon, DHL) | 0.027 | 58 |
| 5 | Indianapolis | 0.021 | 50 |
| 6 | Honolulu | 0.018 | 30 |
| 7 | Ontario, California | 0.017 | 68 |
| 8 | Miami | 0.017 | 22 |
| 14 | Rockford, Illinois | 0.011 | 364 |

The two biggest freight hubs in the country are 91st and 96th for
passengers. Rockford, 14th for freight, is 364th. Anchorage is the one
airport near the top of both: Alaska's passenger hub, and a cargo
crossroads in its own right.

```sql
SELECT id, pagerank, rank() OVER (ORDER BY pagerank DESC) AS freight_rank
FROM pagerank(freight, weight => freight);
```

The routes differ as much as the hubs. **Of 10,928 freight routes, 3,129 have
no passenger service at all, and they carry 37% of the freight.** 186
airports have freight routes and no passenger routes. And only 5.2% of the
freight rides in the holds of scheduled passenger planes; the rest flies on
freighters.

Louvain community detection makes the difference plain. On the passenger
network it draws regions you could draw by hand. On the freight network it
draws companies:

| Region's busiest airports | Airports | Share of freight |
|---|---:|---:|
| Anchorage, Louisville, Miami (UPS) | 248 | 34% |
| Memphis, Indianapolis, Newark (FedEx) | 202 | 29% |
| Cincinnati, Rockford, Houston (Amazon, DHL) | 182 | 26% |
| Ontario, Los Angeles, Oakland (the West Coast) | 42 | 11% |

Nothing in the data names a carrier. The graph found the integrators'
networks from pounds of freight alone.

## Close a hub, count the people

The first post closed Denver and counted the airports cut off. With T-100 we
can count people. `articulation_points` finds every airport whose closure
splits the network; give it the passengers who board at each airport and it
also sums the traffic of the towns each closure strands. One call checks
every airport:

```sql
SELECT a.code, p.stranded, p.stranded_weight AS stranded_passengers
FROM articulation_points(
       flights,
       values => (SELECT src, sum(passengers) FROM routes GROUP BY src)) p
JOIN airports a USING (id)
WHERE p.articulation_point
ORDER BY stranded_passengers DESC;
```

| Hub closed | Towns cut off | Passengers who boarded there in 15 months |
|---|---:|---:|
| Denver | 13 | 215,835 |
| Anchorage | 15 | 156,256 |
| Guam | 3 | 125,749 |
| Seattle | 2 | 100,418 |
| Chicago O'Hare | 8 | 97,003 |
| Minneapolis | 4 | 71,825 |
| Boston | 6 | 67,043 |

Denver's thirteen are the plains and the mountains: Alliance, North Platte
and McCook in Nebraska, Dodge City, Hays and Liberal in Kansas, Alamosa in
Colorado, Gillette, Sheridan and Riverton in Wyoming, and more. Guam strands
Saipan, Tinian and Rota. Seattle strands only Wenatchee and Walla Walla, but
they are busy enough to put it fourth.

Atlanta, the busiest airport in the country, strands nobody; nor do Charlotte, Phoenix or Los Angeles. Size and
fragility are different things: a hub with many hubs as neighbours can close
without cutting anyone off.

## The towns the government pays to keep

Many of those towns are on a list. The Department of Transportation's
**Essential Air Service** program pays airlines to keep scheduled flights at
small communities that would otherwise lose them. We joined DOT's November
2026 status report, 184 communities with their annual subsidies, to the
graph.

182 of the 184 are in the network. **53 of them are cut off by a single
airport closing.** Their contracts add up to $200 million of the $713
million a year the program pays. Here a `LATERAL` join does the what-if for
every hub at once, closing each in turn with `exclude =>`:

```sql
SELECT h.hub, c.id, c.connected_components
FROM hubs h,
     LATERAL connected_components(flights, exclude => h.hub) c;
```

| Hub closed | EAS towns cut off | Their subsidy a year |
|---|---:|---:|
| Denver | 9 | $55.0M |
| Anchorage | 7 | $5.6M |
| Boston | 6 | $30.3M |
| Billings | 5 | $19.1M |
| Chicago O'Hare | 4 | $28.7M |
| Minneapolis | 4 | $25.2M |

Denver is the single point of failure for $55 million a year of federal
spending on air service. Billings, Montana, is not a hub anyone would name,
but five subsidised towns on the Hi-Line (Glendive, Glasgow, Havre, Wolf
Point and Sidney) reach the world only through it.

## Month by month

Fifteen months of data is fifteen graphs. In Ursa it can be one: a graph of
monthly routes, and a `LATERAL` PageRank per month that weights the other
months' routes zero and leaves out the airports with no flights that month:

```sql
SELECT m.year, m.month, p.id, p.pagerank
FROM months m,
     LATERAL pagerank(
       monthly,
       weight => CASE WHEN year = m.year AND month = m.month
                      THEN passengers ELSE 0 END,
       -- leave out the airports with no route that month
       exclude => (SELECT id FROM airports
                   WHERE id NOT IN (SELECT src FROM monthly_routes x
                                    WHERE x.year = m.year AND x.month = m.month)
                     AND id NOT IN (SELECT dst FROM monthly_routes x
                                    WHERE x.year = m.year AND x.month = m.month))) p;
```

(On February 2026 that gives exactly the PageRank of a graph built from
February's rows alone.)

The core doesn't move. **Denver has the highest PageRank in every one of the
fifteen months**, and Atlanta, O'Hare, Dallas/Fort Worth and Seattle fill the
next four places in every month, only trading order. The edge breathes:
routes fall from 9,304 in July 2025 to 8,000 in February 2026 and come back to
9,323 in July 2026.

Below the top, the snowbirds show up. Each airport's best and worst month:

| Airport | Best rank | When | Worst rank | When |
|---|---:|---|---:|---|
| Fort Myers | 35 | Feb 2026 | 66 | Aug 2025 |
| Palm Beach | 46 | Feb 2026 | 73 | Jul 2025 |
| San Juan | 37 | Dec 2025 | 59 | Sep 2025 |
| Maui | 47 | Dec 2025 | 68 | Sep 2025 |
| Fort Lauderdale | 18 | Dec 2025 | 35 | Sep 2025 |
| Miami | 15 | Jan 2026 | 28 | Sep 2025 |

The busiest routes that don't fly all year are the same story in reverse
directions. Palm Springs gets O'Hare and Minneapolis from September to late spring.
Bangor, Maine, gets O'Hare and Charlotte from April to November, and
Kalispell, for Glacier National Park, gets Dallas/Fort Worth from May to
October.

## A year on

Fifteen months give one full year-over-year comparison, July to September.
Between 2025 and 2026, **2,164 routes appeared and 1,894 disappeared**, out
of about 10,500, while passengers fell 1.6%, from 221.9 million to 218.3
million. The busiest new routes are Wichita to Chicago Midway and Little Rock
to Nashville; the busiest gone is Dallas Love Field to O'Hare.

Without the crosswalk, the top of the "new routes" list would be Palm
Beach's old routes under their new code. That's the kind of thing a graph
analysis shows you quickly, because a renamed hub looks like a network event.

## New York to the Bay Area, in seats

T-100 has seats, so routes have capacities, and capacities mean max flow.
How many seats a month can fly from New York (JFK, LaGuardia, Newark) to the
Bay Area (San Francisco, Oakland, San Jose)? `max_flow` takes a list of
sources and targets, and `max_steps` limits the trips to nonstop or one stop:

```sql
SELECT max_flow
FROM max_flow(flights,
              source => (SELECT id FROM airports WHERE code IN ('JFK', 'LGA', 'EWR')),
              target => (SELECT id FROM airports WHERE code IN ('SFO', 'OAK', 'SJC')),
              capacity => seats, max_steps => 2);
```

| Trip | Seats a month |
|---|---:|
| Nonstop | 172,592 |
| At most one stop | 1,770,799 |
| Any number of stops | 2,902,278 |

Allowing one stop multiplies the capacity by ten. Allowing any number of
stops just finds every seat into the Bay Area: with enough connections, the
bottleneck is the last flight in, not New York. That's why the hop limit
matters on a route network. The one-stop seats connect mostly in Los Angeles
(219,000 a month), Denver (136,000), O'Hare (102,000) and Las Vegas
(97,000).

These are seats that fly, not seats for sale to New Yorkers: the Denver to
San Francisco flight carries Denver's passengers too. T-100 has no
itineraries, so the flow is an upper bound, the most the network could carry
if New York had it to itself.

## What Ursa can't do yet

Every number above is one SQL file against public data, and the whole run
of 28 queries takes nine seconds on a 4-core Linux machine. Two things were harder
than they should be. One graph per month takes the weight-and-exclude trick
above; a `partition_by =>` on the algorithm would say it directly. And
`max_steps` stops at two: two-stop capacity isn't supported yet. Both are on
the list.

## The fifteen months, on your machine

The prepared graphs are public. With Ursa built:

```bash
cargo build --release -p ursa-cli
python3 usecases/airlines/fetch.py --months all
python3 usecases/airlines/prep.py --size mid
python3 usecases/airlines/run.py --size mid
```

Or point `run.py --size mid --data https://data.ursagraph.dev/usecases/airlines/v1/mid`
at the published files and download nothing.

The data: BTS T-100 Domestic Segment (Data Bank 28DS), all carriers, July
2025 to September 2026, and DOT's Essential Air Service status reports for
November 2026. Both are US government works in the public domain.
