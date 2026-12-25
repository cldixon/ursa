# Provenance of these files

A year of US air traffic, one of the hosted Console's datasets
(https://console.ursagraph.dev, `web/demo/`). Built by `../prepare.py --t100`
from the four BTS T-100 Domestic Segment exports that `../README.md` names
(July 2025 to September 2026); `setup.sql` there says what each table is for.

| File | Rows | What |
|---|---:|---|
| `airports.parquet` | 720 | The airports, with the year's passengers |
| `routes.parquet` | 14,235 | The routes of the year to September 2026 |
| `routes_monthly.parquet` | 134,051 | What each route carried in each of fifteen months |
| `airports_monthly.parquet` | | Each airport's totals by month, and its high season |
| `places.parquet` | | Where each airport is on a map of the US |

To make them again:

```bash
python3 usecases/airlines/console-demo/prepare.py --out /tmp/year --t100 \
  db28seg.dd.wac.202507.202606.asc db28seg.dd.wac.202508.202607.asc \
  db28seg.dd.wac.202509.202608.asc db28seg.dd.wac.202510.202609.asc
cp /tmp/year/*.parquet usecases/airlines/console-demo/year/
```

## Licence

T-100 is a work of the US government (Bureau of Transportation Statistics), in
the public domain. The airports' names and coordinates are from the OpenFlights
Airport Database, under the Open Database License (ODbL) 1.0:
https://opendatacommons.org/licenses/odbl/1-0/. This derived database is made
available under the ODbL 1.0 too. Source: https://openflights.org/data.
