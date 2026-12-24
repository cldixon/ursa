-- Accounts are nodes; an edge is one transfer, from the payer to the payee.
-- {data} is the size's data directory: sample/ is a generated ledger with
-- planted laundering, mid is IBM's HI-Small set.
CREATE VIEW accounts AS FROM '{data}/nodes.parquet';
-- Transfers from an account to itself are left out: no pattern uses them.
CREATE VIEW transfers AS SELECT * FROM '{data}/edges.parquet' WHERE src <> dst;
CREATE PROPERTY GRAPH ledger
  VERTEX TABLES (accounts)
  EDGE TABLES (transfers SOURCE KEY (src) REFERENCES accounts (id)
                         DESTINATION KEY (dst) REFERENCES accounts (id));

-- The right answers: which transfers belong to which planted attempt.
-- decoy = 1 marks the look-alikes, which are not laundering.
CREATE VIEW truth AS FROM '{data}/truth.parquet';

-- The same ledger turned inside out: here each transfer is a node, and an edge
-- runs from a transfer to every later one that its payee makes within 72 hours.
-- A path in this graph is money moving forward in time, whatever its length,
-- so "each transfer later than the last" needs no condition in the pattern.
CREATE VIEW follows AS
  SELECT i.tx AS earlier, o.tx AS later,
         date_part('epoch', o.ts - i.ts) / 60 AS minutes, o.paid / i.received AS kept
  FROM transfers i JOIN transfers o ON o.src = i.dst
  WHERE o.ts > i.ts AND o.ts <= i.ts + INTERVAL '72' HOUR;
CREATE PROPERTY GRAPH money
  VERTEX TABLES (transfers KEY (tx))
  EDGE TABLES (follows SOURCE KEY (earlier) REFERENCES transfers (tx)
                       DESTINATION KEY (later) REFERENCES transfers (tx));

-- Only the quick hand-overs: passed on within 2 hours, 90% to 100% of the money.
CREATE VIEW passed_on AS SELECT * FROM follows WHERE minutes <= 120 AND kept BETWEEN 0.9 AND 1.0;
CREATE PROPERTY GRAPH relay
  VERTEX TABLES (transfers KEY (tx))
  EDGE TABLES (passed_on SOURCE KEY (earlier) REFERENCES transfers (tx)
                         DESTINATION KEY (later) REFERENCES transfers (tx));
