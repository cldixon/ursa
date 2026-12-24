## AD supersession chains and fleet exposure: sample, ursa 0.17.0-dev (e00425e16)

- Data: `usecases/ad-chains/sample`
- Host: cloud-4cpu-16gb, 4 CPUs, 16.87 GB
- Started 2026-12-24T14:42:36Z; total 1.3 s

| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |
|---|---|---:|---:|---:|---:|---|---|
| define | ok | 0.20 | 0.05 | 0.00 | 0.05 |  |  |
| 01-in-force | ok | 0.10 | 0.02 | 0.01 | 0.07 | in force, never part of a chain 50 19... | pass |
| 02-chain-ends | ok | 0.07 | 0.03 | 0.01 | 0.07 | 2019-48-04 2019-03-02 Flap tracks and... | pass |
| 03-history | ok | 0.10 | 0.04 | 0.01 | 0.07 | 1 2009-55-08 2009-06-01 Flap tracks a... | pass |
| 04-line-to-first | ok | 0.11 | 0.04 | 0.01 | 0.07 | 1 2019-48-04 2009-55-08 2009-06-01 Fl... | pass |
| 05-fleet-exposure | ok | 0.08 | 0.05 | 0.01 | 0.07 | N00001 NORWICK 710-300 1990-54-20 199... | pass |
| 06-records-to-keep | ok | 0.07 | 0.02 | 0.01 | 0.07 | 1972-41-09 1989-48-01 1  | pass |
| 07-models | ok | 0.05 | 0.02 | 0.00 | 0.07 | VELMORA V90A 16 20 | pass |
| 08-longest-chain | ok | 0.04 | 0.01 | 0.01 | 0.07 | 1 2021-49-14 2011-60-03 2021-04-14 Af... | pass |
| 09-families | ok | 0.14 | 0.02 | 0.01 | 0.07 | 1985-46-44 1985-46-44 42 22 3 BRACKWA... | pass |
| 10-text-matching | ok | 0.09 | 0.02 | 0.00 | 0.07 | ad all models 3 30 3 | pass |
| 11-left-over | ok | 0.10 | 0.02 | 0.01 | 0.07 | link no AD number 2015-65-05 supersed... | pass |

\* Each step's own `ursa` process. **Memory** is the process's own memory, without the pages of the memory-mapped stored index (clean file pages the kernel can drop and read again): the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms. **Peak RSS** is `ru_maxrss` from `wait4`; it also counts file pages (the binary, and the mapped index pages a step read), so it overstates what an index-reading step uses. Empty when not measured.

## Answers (sample)

Every query's answer, up to 60 rows of each, from `answers.py`.

The sample is made up: no number here is about real aircraft.

### 01-in-force

| status | ads | first_ad | last_ad |
|---|---|---|---|
| in force, never part of a chain | 50 | 1985-41-46 | 2022-45-11 |
| in force, the end of a chain | 77 | 1988-63-25 | 2021-50-35 |
| superseded | 126 | 1985-46-44 | 2016-42-38 |
| superseded by an AD the data does not have | 1 | 2013-59-10 | 2013-59-10 |

### 02-chain-ends

| ad | effective_date | subject | earlier_ads | steps_back | oldest |
|---|---|---|---|---|---|
| 2019-48-04 | 2019-03-02 | Flap tracks and actuators | 6 | 4 | 1990-43-06 |
| 2021-49-14 | 2021-04-14 | Aft bulkhead cracks (correction) | 5 | 5 | 1987-41-02 |
| 1993-42-42 | 1993-01-21 | Rudder control rod | 3 | 3 | 1985-46-44 |
| 1995-54-21 | 1995-06-18 | Engine mount bolts | 3 | 3 | 1986-43-23 |
| 2003-55-22 | 2003-06-03 | Hydraulic line chafing | 3 | 3 | 1990-56-29 |
| 2004-42-43 | 2004-01-21 | Door latch inspection | 3 | 3 | 1994-63-35 |
| 2004-47-49 | 2004-03-25 | Wing spar cracks | 3 | 3 | 1987-62-44 |
| 2004-60-40 | 2004-09-06 | Wing spar cracks | 3 | 3 | 1990-57-34 |
| 2007-44-28 | 2007-02-13 | Wing spar cracks | 3 | 3 | 1996-60-39 |
| 2010-56-27 | 2010-07-14 | Hydraulic line chafing | 3 | 3 | 1995-51-22 |
| 2011-52-37 | 2011-05-26 | Elevator trim tab | 3 | 3 | 1995-60-23 |
| 2011-66-38 | 2011-11-22 | Engine mount bolts | 3 | 3 | 1993-52-25 |
| 2018-58-34 | 2018-08-10 | Pitot heat indication | 3 | 3 | 2005-63-41 |
| 2019-50-20 | 2019-04-28 | Wing spar cracks | 3 | 3 | 2007-47-49 |
| 2021-50-35 | 2021-04-02 | Cabin pressure relief valve | 3 | 3 | 2009-63-45 |
| 1992-60-45 | 1992-09-07 | Cabin pressure relief valve | 2 | 2 | 1986-51-46 |
| 1993-64-38 | 1993-10-27 | Engine mount bolts | 2 | 2 | 1988-41-30 |
| 1998-46-41 | 1998-03-10 | Door latch inspection | 2 | 2 | 1992-58-25 |
| 1998-47-29 | 1998-03-21 | Rudder control rod | 2 | 2 | 1988-65-31 |
| 1999-45-41 | 1999-02-28 | Cabin pressure relief valve | 2 | 2 | 1989-61-35 |
| 1999-57-27 | 1999-07-27 | Hydraulic line chafing | 2 | 2 | 1990-42-32 |
| 2003-58-26 | 2003-08-09 | Elevator trim tab | 2 | 2 | 1993-45-35 |
| 2004-47-28 | 2004-03-21 | Hydraulic line chafing | 2 | 2 | 1993-41-26 |
| 2005-48-48 | 2005-04-07 | Landing gear actuator | 2 | 2 | 1996-65-37 |
| 2005-60-48 | 2005-09-08 | Elevator trim tab | 2 | 2 | 1999-51-41 |

### 03-history

| steps_back | ad | effective_date | subject |
|---|---|---|---|
| 1 | 2009-55-08 | 2009-06-01 | Flap tracks and actuators |
| 2 | 2002-42-10 | 2002-01-15 | Flap track wear |
| 2 | 2004-61-07 | 2004-09-14 | Flap actuator bolts |
| 3 | 1995-50-02 | 1995-04-25 | Flap track wear |
| 3 | 1998-46-13 | 1998-03-06 | Flap actuator bolts |
| 4 | 1990-43-06 | 1990-01-28 | Flap track wear |

### 04-line-to-first

| step | ad | replaced | replaced_dated | replaced_subject | stated_by |
|---|---|---|---|---|---|
| 1 | 2019-48-04 | 2009-55-08 | 2009-06-01 | Flap tracks and actuators | both |
| 2 | 2009-55-08 | 2002-42-10 | 2002-01-15 | Flap track wear | both |
| 3 | 2002-42-10 | 1995-50-02 | 1995-04-25 | Flap track wear | both |
| 4 | 1995-50-02 | 1990-43-06 | 1990-01-28 | Flap track wear | both |

### 05-fleet-exposure

| aircraft | model | ad | effective_date | subject | rule |
|---|---|---|---|---|---|
| N00001 | NORWICK 710-300 | 1990-54-20 | 1990-06-18 | Cabin pressure relief valve | exact |
| N00001 | NORWICK 710-300 | 1993-64-38 | 1993-10-27 | Engine mount bolts | exact |
| N00001 | NORWICK 710-300 | 1995-54-21 | 1995-06-18 | Engine mount bolts | exact |
| N00001 | NORWICK 710-300 | 1996-56-40 | 1996-07-16 | Hydraulic line chafing | exact |
| N00001 | NORWICK 710-300 | 1997-56-30 | 1997-07-15 | Engine mount bolts | exact |
| N00001 | NORWICK 710-300 | 2000-44-37 | 2000-02-15 | Cabin pressure relief valve | exact |
| N00001 | NORWICK 710-300 | 2001-63-28 | 2001-10-12 | Engine mount bolts | exact |
| N00001 | NORWICK 710-300 | 2002-60-47 | 2002-09-07 | Engine mount bolts | exact |
| N00001 | NORWICK 710-300 | 2004-45-50 | 2004-02-02 | Door latch inspection | exact |
| N00001 | NORWICK 710-300 | 2008-45-47 | 2008-02-01 | Elevator trim tab | exact |
| N00001 | NORWICK 710-300 | 2014-49-33 | 2014-04-17 | Fuel pump wiring | exact |
| N00001 | NORWICK 710-300 | 2017-48-50 | 2017-04-07 | Landing gear actuator | exact |
| N00001 | NORWICK 710-300 | 2021-49-14 | 2021-04-14 | Aft bulkhead cracks (correction) | exact |
| N00002 | NORWICK 710-300 | 1990-54-20 | 1990-06-18 | Cabin pressure relief valve | exact |
| N00002 | NORWICK 710-300 | 1993-64-38 | 1993-10-27 | Engine mount bolts | exact |
| N00002 | NORWICK 710-300 | 1995-54-21 | 1995-06-18 | Engine mount bolts | exact |
| N00002 | NORWICK 710-300 | 1996-56-40 | 1996-07-16 | Hydraulic line chafing | exact |
| N00002 | NORWICK 710-300 | 1997-56-30 | 1997-07-15 | Engine mount bolts | exact |
| N00002 | NORWICK 710-300 | 2000-44-37 | 2000-02-15 | Cabin pressure relief valve | exact |
| N00002 | NORWICK 710-300 | 2001-63-28 | 2001-10-12 | Engine mount bolts | exact |
| N00002 | NORWICK 710-300 | 2002-60-47 | 2002-09-07 | Engine mount bolts | exact |
| N00002 | NORWICK 710-300 | 2004-45-50 | 2004-02-02 | Door latch inspection | exact |
| N00002 | NORWICK 710-300 | 2008-45-47 | 2008-02-01 | Elevator trim tab | exact |
| N00002 | NORWICK 710-300 | 2014-49-33 | 2014-04-17 | Fuel pump wiring | exact |
| N00002 | NORWICK 710-300 | 2017-48-50 | 2017-04-07 | Landing gear actuator | exact |
| N00002 | NORWICK 710-300 | 2021-49-14 | 2021-04-14 | Aft bulkhead cracks (correction) | exact |
| N00003 | NORWICK 710-300 | 1990-54-20 | 1990-06-18 | Cabin pressure relief valve | exact |
| N00003 | NORWICK 710-300 | 1993-64-38 | 1993-10-27 | Engine mount bolts | exact |
| N00003 | NORWICK 710-300 | 1995-54-21 | 1995-06-18 | Engine mount bolts | exact |
| N00003 | NORWICK 710-300 | 1996-56-40 | 1996-07-16 | Hydraulic line chafing | exact |
| N00003 | NORWICK 710-300 | 1997-56-30 | 1997-07-15 | Engine mount bolts | exact |
| N00003 | NORWICK 710-300 | 2000-44-37 | 2000-02-15 | Cabin pressure relief valve | exact |
| N00003 | NORWICK 710-300 | 2001-63-28 | 2001-10-12 | Engine mount bolts | exact |
| N00003 | NORWICK 710-300 | 2002-60-47 | 2002-09-07 | Engine mount bolts | exact |
| N00003 | NORWICK 710-300 | 2004-45-50 | 2004-02-02 | Door latch inspection | exact |
| N00003 | NORWICK 710-300 | 2008-45-47 | 2008-02-01 | Elevator trim tab | exact |
| N00003 | NORWICK 710-300 | 2014-49-33 | 2014-04-17 | Fuel pump wiring | exact |
| N00003 | NORWICK 710-300 | 2017-48-50 | 2017-04-07 | Landing gear actuator | exact |
| N00003 | NORWICK 710-300 | 2021-49-14 | 2021-04-14 | Aft bulkhead cracks (correction) | exact |
| N00004 | NORWICK 710-400 | 1995-54-21 | 1995-06-18 | Engine mount bolts | exact |
| N00004 | NORWICK 710-400 | 1996-56-40 | 1996-07-16 | Hydraulic line chafing | exact |
| N00004 | NORWICK 710-400 | 2000-44-37 | 2000-02-15 | Cabin pressure relief valve | exact |
| N00004 | NORWICK 710-400 | 2002-60-47 | 2002-09-07 | Engine mount bolts | exact |
| N00004 | NORWICK 710-400 | 2004-45-50 | 2004-02-02 | Door latch inspection | exact |
| N00004 | NORWICK 710-400 | 2008-45-47 | 2008-02-01 | Elevator trim tab | exact |
| N00004 | NORWICK 710-400 | 2016-64-15 | 2016-10-23 | Life-limited parts | exact |
| N00004 | NORWICK 710-400 | 2021-49-14 | 2021-04-14 | Aft bulkhead cracks (correction) | exact |
| N00005 | NORWICK 720-200 | 1997-44-39 | 1997-02-15 | Wing spar cracks | exact |
| N00005 | NORWICK 720-200 | 1997-58-46 | 1997-08-12 | Cabin pressure relief valve | series |
| N00005 | NORWICK 720-200 | 1999-45-41 | 1999-02-28 | Cabin pressure relief valve | series |
| N00005 | NORWICK 720-200 | 1999-54-44 | 1999-06-22 | Pitot heat indication | exact |
| N00005 | NORWICK 720-200 | 1999-57-27 | 1999-07-27 | Hydraulic line chafing | series |
| N00005 | NORWICK 720-200 | 2004-47-28 | 2004-03-21 | Hydraulic line chafing | exact |
| N00005 | NORWICK 720-200 | 2007-42-42 | 2007-01-21 | Hydraulic line chafing | exact |
| N00005 | NORWICK 720-200 | 2008-44-40 | 2008-02-15 | Wing spar cracks | series |
| N00005 | NORWICK 720-200 | 2010-46-45 | 2010-03-11 | Wing spar cracks | exact |
| N00005 | NORWICK 720-200 | 2010-65-34 | 2010-11-08 | Hydraulic line chafing | exact |
| N00005 | NORWICK 720-200 | 2015-65-05 | 2015-11-03 | Oxygen mask | exact |
| N00005 | NORWICK 720-200 | 2018-58-34 | 2018-08-10 | Pitot heat indication | exact |
| N00006 | QUILLON Q300-201 | 1989-52-29 | 1989-05-24 | Fuel pump wiring | exact |

103 rows; the first 60 shown.

### 06-records-to-keep

| earlier_ad | now_covered_by | steps_back | subject |
|---|---|---|---|
| 1972-41-09 | 1989-48-01 | 1 |  |
| 1986-43-23 | 1995-54-21 | 3 | Engine mount bolts |
| 1986-51-46 | 1992-60-45 | 2 | Cabin pressure relief valve |
| 1986-53-28 | 1990-54-20 | 1 | Cabin pressure relief valve |
| 1987-41-02 | 2021-49-14 | 5 | Aft bulkhead cracks |
| 1987-65-38 | 1993-42-38 | 1 | Hydraulic line chafing |
| 1988-41-30 | 1993-64-38 | 2 | Engine mount bolts |
| 1988-65-31 | 1998-47-29 | 2 | Rudder control rod |
| 1989-61-35 | 1999-45-41 | 2 | Cabin pressure relief valve |
| 1989-65-36 | 1992-60-45 | 1 | Cabin pressure relief valve |
| 1990-42-32 | 1999-57-27 | 2 | Hydraulic line chafing |
| 1990-43-06 | 2019-48-04 | 4 | Flap track wear |
| 1990-64-24 | 1995-54-21 | 2 | Engine mount bolts |
| 1991-45-25 | 1993-64-38 | 1 | Engine mount bolts |
| 1991-47-05 | 2021-49-14 | 4 | Aft bulkhead cracks |
| 1992-53-21 | 1998-47-29 | 1 | Rudder control rod |
| 1992-58-25 | 1998-46-41 | 2 | Door latch inspection |
| 1992-59-40 | 1996-51-33 | 1 | Wing spar cracks |
| 1993-41-26 | 2004-47-28 | 2 | Hydraulic line chafing |
| 1993-57-41 | 1995-54-21 | 1 | Engine mount bolts |
| 1993-66-41 | 1997-58-46 | 1 | Cabin pressure relief valve |
| 1994-63-35 | 2004-42-43 | 3 | Door latch inspection |
| 1994-64-27 | 1998-46-41 | 1 | Door latch inspection |
| 1995-42-31 | 1999-45-41 | 1 | Cabin pressure relief valve |
| 1995-46-20 | 2001-63-28 | 1 | Engine mount bolts |
| 1995-50-02 | 2019-48-04 | 3 | Flap track wear |
| 1995-50-39 | 1999-57-27 | 1 | Hydraulic line chafing |
| 1995-64-39 | 2000-59-30 | 1 | Door latch inspection |
| 1996-52-11 | 2021-49-14 | 3 | Aft bulkhead cracks |
| 1997-54-22 | 2000-44-37 | 1 | Cabin pressure relief valve |
| 1998-42-08 | 1998-42-08R1 | 1 | Clutch shaft |
| 1998-46-13 | 2019-48-04 | 3 | Flap actuator bolts |
| 1998-51-33 | 2004-47-28 | 1 | Hydraulic line chafing |
| 1998-55-31 | 2004-42-43 | 2 | Door latch inspection |
| 1998-61-27 | 2002-60-47 | 1 | Engine mount bolts |
| 1999-44-22 | 2003-46-20 | 1 | Cabin pressure relief valve |
| 1999-44-50 | 2005-66-30 | 1 | Cabin pressure relief valve |
| 2000-41-31 | 2006-62-41 | 1 | Wing spar cracks |
| 2002-42-10 | 2019-48-04 | 2 | Flap track wear |
| 2002-47-35 | 2007-42-42 | 1 | Hydraulic line chafing |
| 2002-48-32 | 2004-45-50 | 1 | Door latch inspection |
| 2002-54-45 | 2004-42-43 | 1 | Door latch inspection |
| 2003-44-09 | 2021-49-14 | 2 | Aft bulkhead cracks |
| 2003-64-31 | 2007-45-31 | 1 | Rudder control rod |
| 2004-41-31 | 2010-46-45 | 1 | Wing spar cracks |
| 2004-61-07 | 2019-48-04 | 2 | Flap actuator bolts |
| 2005-53-20 | 2008-45-47 | 1 | Elevator trim tab |
| 2005-55-36 | 2007-66-28 | 1 | Fuel pump wiring |
| 2005-63-41 | 2018-58-34 | 3 | Pitot heat indication |
| 2006-54-38 | 2017-48-50 | 2 | Landing gear actuator |
| 2006-58-34 | 2008-44-40 | 1 | Wing spar cracks |
| 2007-47-49 | 2019-50-20 | 3 | Wing spar cracks |
| 2008-44-36 | 2010-65-34 | 1 | Hydraulic line chafing |
| 2008-54-49 | 2011-63-34 | 1 | Engine mount bolts |
| 2008-59-48 | 2010-48-41 | 1 | Pitot heat indication |
| 2009-48-50 | 2014-49-33 | 1 | Fuel pump wiring |
| 2009-52-23 | 2018-58-34 | 2 | Pitot heat indication |
| 2009-55-08 | 2019-48-04 | 1 | Flap tracks and actuators |
| 2011-48-36 | 2019-50-20 | 2 | Wing spar cracks |
| 2011-60-03 | 2021-49-14 | 1 | Aft bulkhead cracks |

63 rows; the first 60 shown.

### 07-models

| model | ads_in_force | aircraft |
|---|---|---|
| VELMORA V90A | 16 | 20 |
| BRACKWATER BR66 | 15 | 22 |
| BRACKWATER BR44 | 13 | 24 |
| BRACKWATER BR44-II | 13 | 21 |
| NORWICK 710-300 | 13 | 3 |
| NORWICK 720-100 | 12 | 3 |
| NORWICK 720-200 | 12 | 1 |
| QUILLON Q400-401 | 12 | 1 |
| QUILLON Q300-201 | 11 | 2 |
| QUILLON Q300-101 | 10 | 4 |
| QUILLON Q300-102 | 10 | 3 |
| VELMORA V100 | 10 | 24 |
| VELMORA V90 | 10 | 16 |
| TARNFIELD T12 | 9 | 22 |
| TARNFIELD T12A | 9 | 21 |
| TARNFIELD T18 | 9 | 20 |
| NORWICK 710-400 | 8 | 1 |
| TARNFIELD T12B | 8 | 19 |
| TARNFIELD T18R | 8 | 17 |
| TARNFIELD T20 | 7 | 28 |

### 08-longest-chain

| step | ad | replaced | effective_date | subject |
|---|---|---|---|---|
| 1 | 2021-49-14 | 2011-60-03 | 2021-04-14 | Aft bulkhead cracks (correction) |
| 2 | 2011-60-03 | 2003-44-09 | 2011-08-03 | Aft bulkhead cracks |
| 3 | 2003-44-09 | 1996-52-11 | 2003-02-10 | Aft bulkhead cracks |
| 4 | 1996-52-11 | 1991-47-05 | 1996-05-21 | Aft bulkhead cracks |
| 5 | 1991-47-05 | 1987-41-02 | 1991-03-17 | Aft bulkhead cracks |

### 09-families

| group_id | first_ad | ads | in_force | models | first_model | last_model |
|---|---|---|---|---|---|---|
| 1985-46-44 | 1985-46-44 | 42 | 22 | 3 | BRACKWATER BR44 | BRACKWATER BR66 |
| 1986-43-23 | 1986-43-23 | 32 | 13 | 3 | NORWICK 710-200 | NORWICK 710-400 |
| 1987-62-44 | 1987-62-44 | 32 | 16 | 2 | VELMORA V90 | VELMORA V90A |
| 1985-41-46 | 1985-41-46 | 27 | 13 | 3 | TARNFIELD T12 | TARNFIELD T12B |
| 1989-61-35 | 1989-61-35 | 26 | 12 | 2 | NORWICK 720-100 | NORWICK 720-200 |
| 1987-43-22 | 1987-43-22 | 24 | 12 | 1 | QUILLON Q400-401 | QUILLON Q400-401 |
| 1986-43-23 | 1988-65-31 | 23 | 11 | 4 | NORWICK 710-400 | QUILLON Q300-201 |
| 1986-46-27 | 1986-46-27 | 22 | 10 | 1 | VELMORA V100 | VELMORA V100 |
| 1985-41-46 | 1989-48-01 | 12 | 7 | 3 | TARNFIELD T12A | TARNFIELD T20 |
| 1985-41-46 | 1991-51-39 | 11 | 8 | 2 | TARNFIELD T18 | TARNFIELD T18R |

### 10-text-matching

| source | rule | texts | uses | models |
|---|---|---|---|---|
| ad | all models | 3 | 30 | 3 |
| ad | exact | 52 | 340 | 21 |
| ad | family, a guess | 6 | 21 | 3 |
| ad | no aircraft | 2 | 2 | 2 |
| ad | series | 10 | 54 | 5 |
| ad | unmatched | 1 | 1 | 0 |
| aircraft | make in no AD | 1 | 2 | 0 |
| aircraft | registry | 41 | 276 | 21 |

### 11-left-over

| what | why | text | uses |
|---|---|---|---|
| link | no AD number | 2015-65-05 supersedes \| See AMOC letter | 1 |
| link | supersedes a later AD | 2008-47-07 supersedes \| 2018-47-07 | 1 |
| link | the AD itself | 2005-63-04 supersedes \| 2005-63-04 | 1 |
| model text | family, a guess | Quillon Aviation S.A.S. \| Q300 | 6 |
| model text | family, a guess | Quillon \| Q300 | 15 |
| model text | no aircraft | Dunmarrow Engines PLC \| DM56-3 turbofan engines | 1 |
| model text | no aircraft | Norwick Aeroplane Company \| Model 700-100 airplanes | 1 |
| model text | unmatched | Tarnfield Aircraft Company \| Various; see paragraph (c) of the AD | 1 |

