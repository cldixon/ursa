//! A segment file against the reference model: everything written reads
//! back, whatever the page size, the prelude budget and the way it is
//! opened; and reads cost the round trips the spec says they do.

mod common;

use common::{open, Model, Rng};
use ursa_format::graph::{permute_keys, Csr, Order};
use ursa_format::io::{MemSource, Session, Step};
use ursa_format::keys::{Key, KeyRef, Keys};
use ursa_format::meta::SegmentKind;
use ursa_format::segment::{AdjKind, OpenOptions, Segment};
use ursa_format::view::{Direction, OneHopQuery, View};
use ursa_format::writer::{
    write_base, BaseInput, Column, ColumnValues, EdgeTable, NodeGroup, WriteOptions,
};

fn check_against(model: &Model, bytes: Vec<u8>, open_opts: &OpenOptions) {
    let (session, seg) = open(bytes, open_opts);
    assert_eq!(seg.meta().kind, SegmentKind::Base);
    assert_eq!(seg.nodes_end(), model.n());
    seg.verify_all(&session).unwrap();
    // Keys both ways.
    for v in 0..model.n() {
        let node = &model.nodes[v as usize];
        let table = &model.tables[node.table].0;
        let got = session
            .run(|ctx| seg.lookup(ctx, table, node.key.as_ref()))
            .unwrap();
        assert_eq!(got, node.alive.then_some(v), "lookup of node {v}");
        let key = session
            .run(|ctx| seg.with_key(ctx, v, |k| k.map(|k| k.to_owned())))
            .unwrap();
        assert_eq!(key.as_ref(), Some(&node.key));
        assert_eq!(seg.table_of(v), Some(table.as_str()));
    }
    for (table, key) in [("person", Key::Int(1)), ("tag", Key::from("nobody"))] {
        let got = session
            .run(|ctx| seg.lookup(ctx, table, key.as_ref()))
            .unwrap();
        assert_eq!(got, None);
    }
    if model.nodes.iter().any(|n| n.table == 0) {
        // A key of the wrong type is the caller's mistake.
        assert!(session
            .run(|ctx| seg.lookup(ctx, "person", KeyRef::Bytes(b"x")))
            .is_err());
    }
    // Neighbours, both directions, and the edge slots.
    for (et, (name, _, _)) in model.edge_tables.iter().enumerate() {
        let t = seg.edge_table(name).unwrap();
        for (kind, dir_out) in [(AdjKind::Out, true), (AdjKind::In, false)] {
            let mut slots = 0u64;
            for v in 0..model.n() {
                let want = if dir_out {
                    model.out(et, v)
                } else {
                    model.inc(et, v)
                };
                let mut got = Vec::new();
                session
                    .run(|ctx| seg.neighbors(ctx, t, kind, v, &mut got))
                    .unwrap();
                assert_eq!(got, want, "{name} {kind:?} of {v}");
                let slot = session.run(|ctx| seg.edge_slots(ctx, t, kind, v)).unwrap();
                if let Some(r) = slot {
                    assert_eq!(r, slots..slots + want.len() as u64);
                    slots = r.end;
                } else {
                    assert!(want.is_empty());
                }
            }
            assert_eq!(seg.n_edges(t, kind).unwrap(), model.edges[et].len() as u64);
            // The scan sees the same.
            let mut scanned = Vec::new();
            seg.scan(&session, t, kind, 4096, |v, ns| {
                scanned.extend(ns.iter().map(|&u| (v, u)));
                Ok(())
            })
            .unwrap();
            let mut want: Vec<(u32, u32)> = model.edges[et]
                .iter()
                .map(|&(s, d)| if dir_out { (s, d) } else { (d, s) })
                .collect();
            want.sort_unstable();
            assert_eq!(scanned, want);
        }
    }
}

#[test]
fn random_graphs_round_trip_under_every_layout() {
    let mut rng = Rng(11);
    for (n, m) in [(0u32, 0u32), (1, 0), (3, 5), (60, 300), (700, 6000)] {
        let mut model = Model::random(&mut rng, n, m);
        if n >= 60 {
            // Some dead ids, as a compacted base has.
            for v in [5, 17, n - 1] {
                model.kill(v);
            }
        }
        for (page_size, dir_chunk, bucket, budget) in [
            (64u32, 2u32, 4u32, 0u32),
            (512, 7, 64, 1 << 20),
            (32 << 10, 4096, 2048, 512 << 10),
        ] {
            let opts = WriteOptions {
                page_size,
                key_page_size: page_size,
                dir_chunk,
                bucket_records: bucket,
                prelude_budget: budget,
                ..WriteOptions::default()
            };
            let bytes = model.write(&opts);
            assert_eq!(bytes, model.write(&opts), "the writer is deterministic");
            for open_opts in [
                OpenOptions::default(),
                OpenOptions {
                    full: true,
                    ..OpenOptions::default()
                },
                OpenOptions {
                    first_read: 80,
                    ..OpenOptions::default()
                },
            ] {
                check_against(&model, bytes.clone(), &open_opts);
            }
        }
    }
}

/// A graph large enough to have many pages: 20,000 people with string keys.
fn social(n: u32, order: Order) -> (Vec<String>, Csr, Vec<u8>, WriteOptions) {
    let mut rng = Rng(5);
    let mut edges = Vec::new();
    for v in 0..n {
        for _ in 0..(8 + rng.below(40)) {
            // Half near, half anywhere.
            let u = if rng.chance(50) {
                (v + 1 + rng.below(200) as u32) % n
            } else {
                rng.below(u64::from(n)) as u32
            };
            edges.push((v, u));
        }
    }
    let names: Vec<String> = (0..n)
        .map(|i| format!("did:plc:{:024x}", u64::from(i) * 0x9e37))
        .collect();
    let g = Csr::from_edges(n, &edges).unwrap();
    let perm = order.permutation(&g, &g.transpose());
    let g = g.permuted(&perm);
    let keys = permute_keys(&Keys::from_strs(&names), &perm);
    let inc = g.transpose();
    let rank: Vec<f64> = (0..n).map(|v| inc.degree(v) as f64).collect();
    let opts = WriteOptions {
        order: order.name().into(),
        hot_nodes: order.hot(n),
        ..WriteOptions::default()
    };
    let bytes = write_base(
        &BaseInput {
            groups: vec![NodeGroup {
                table: "person".into(),
                keys,
            }],
            dead: vec![],
            edge_tables: vec![EdgeTable {
                name: "follows".into(),
                source: "person".into(),
                destination: "person".into(),
                out: &g,
                in_: Some(&inc),
                columns: vec![],
            }],
            columns: vec![Column {
                name: "in_degree".into(),
                values: ColumnValues::F64(rank),
                topk: 10,
            }],
        },
        &opts,
    )
    .unwrap();
    (names, g, bytes, opts)
}

#[test]
fn reads_take_the_rounds_the_spec_says() {
    let (names, _, bytes, _) = social(
        20_000,
        Order::HotCommunity {
            hot: 512,
            sweeps: 3,
        },
    );
    let len = bytes.len() as u64;
    let mut session = Session::new();
    let file = session.add_file(MemSource::new(bytes));
    // Without the lengths: at most two requests. This file's prelude is
    // under the first read, so one.
    let seg = session
        .run(|ctx| Segment::open(ctx, file, &OpenOptions::default()))
        .unwrap();
    let opened = session.stats();
    assert_eq!((opened.rounds, opened.requests), (1, 1));
    assert!(opened.bytes <= 64 << 10 && opened.bytes < len / 10);
    let h = seg.header().clone();

    let graph = View::single(seg).unwrap();
    let follows = graph.edge_table("follows").unwrap();
    let col = graph.base().column("in_degree").unwrap();

    // The top-k is in the prelude: no request.
    let top = graph.base().topk(col).unwrap();
    assert_eq!(top.len(), 10);
    assert!(top.windows(2).all(|w| w[0].1 >= w[1].1));
    assert_eq!(session.stats(), opened);

    // A key lookup: one round for the bucket, one to confirm the string.
    let key = names[12_345].as_bytes();
    let before = session.stats();
    let node = session
        .run(|ctx| graph.lookup(ctx, "person", KeyRef::Bytes(key)))
        .unwrap()
        .unwrap();
    let d = session.stats().since(&before);
    assert_eq!(d.rounds, 2, "a string key lookup");
    assert!(d.bytes < 128 << 10, "{} bytes", d.bytes);

    // A cold 1-hop with the neighbours' keys and a column: three rounds.
    session.drop_cache();
    let before = session.stats();
    let hop = session
        .run(|ctx| {
            graph.one_hop(
                ctx,
                &OneHopQuery {
                    vertex_table: "person",
                    key: KeyRef::Bytes(key),
                    edge_table: follows,
                    dir: Direction::Out,
                    with_keys: true,
                    column: Some(col),
                    edge_column: None,
                },
            )
        })
        .unwrap()
        .unwrap();
    let d = session.stats().since(&before);
    assert_eq!(hop.node, node);
    assert_eq!(hop.keys.len(), hop.neighbors.len());
    assert_eq!(hop.values.len(), hop.neighbors.len());
    assert_eq!(d.rounds, 3, "a 1-hop with keys and a column");

    // A cold 3-hop: one round a level (the directories came with the open).
    session.drop_cache();
    let before = session.stats();
    let levels = session
        .run(|ctx| graph.k_hop(ctx, follows, Direction::In, &[node], 3, usize::MAX))
        .unwrap();
    let d = session.stats().since(&before);
    assert_eq!(levels.len(), 4);
    assert_eq!(d.rounds, 3, "a 3-hop");

    // Warm: nothing.
    let before = session.stats();
    session
        .run(|ctx| graph.k_hop(ctx, follows, Direction::In, &[node], 3, usize::MAX))
        .unwrap();
    assert_eq!(session.stats().since(&before).rounds, 0);

    // Opened with its lengths, the open is one request of exactly the prelude.
    let (_, _, bytes, _) = social(
        20_000,
        Order::HotCommunity {
            hot: 512,
            sweeps: 3,
        },
    );
    let mut s3 = Session::new();
    let f3 = s3.add_file(MemSource::new(bytes));
    let opts = OpenOptions {
        lengths: Some((h.prelude_len, h.open_len)),
        ..OpenOptions::default()
    };
    s3.run(|ctx| Segment::open(ctx, f3, &opts)).unwrap();
    let st = s3.stats();
    assert_eq!(
        (st.rounds, st.requests, st.bytes),
        (1, 1, u64::from(h.prelude_len))
    );
}

#[test]
fn directories_outside_the_prelude_cost_one_round_once() {
    // No prelude budget: every page directory and the key bucket starts
    // follow the prelude, as they would in a file of billions of edges.
    let (_, g, _, mut opts) = social(20_000, Order::InDegree);
    opts.prelude_budget = 0;
    let inc = g.transpose();
    let bytes = write_base(
        &BaseInput {
            groups: vec![NodeGroup {
                table: "person".into(),
                keys: Keys::Int((0..20_000).map(|i| i * 3).collect()),
            }],
            dead: vec![],
            edge_tables: vec![EdgeTable {
                name: "follows".into(),
                source: "person".into(),
                destination: "person".into(),
                out: &g,
                in_: Some(&inc),
                columns: vec![],
            }],
            columns: vec![],
        },
        &opts,
    )
    .unwrap();
    for full in [false, true] {
        let mut session = Session::new();
        let file = session.add_file(MemSource::new(bytes.clone()));
        let open_opts = OpenOptions {
            full,
            first_read: 1024,
            ..OpenOptions::default()
        };
        let seg = session
            .run(|ctx| Segment::open(ctx, file, &open_opts))
            .unwrap();
        assert!(seg.header().open_len > seg.header().prelude_len);
        let graph = View::single(seg).unwrap();
        let t = graph.edge_table("follows").unwrap();
        let hop = |session: &Session, key: i64| {
            let before = session.stats();
            session
                .run(|ctx| {
                    graph.one_hop(
                        ctx,
                        &OneHopQuery {
                            vertex_table: "person",
                            key: KeyRef::Int(key),
                            edge_table: t,
                            dir: Direction::Out,
                            with_keys: false,
                            column: None,
                            edge_column: None,
                        },
                    )
                })
                .unwrap()
                .unwrap();
            session.stats().since(&before).rounds
        };
        if full {
            // Bucket, page.
            assert_eq!(hop(&session, 300), 2);
            assert_eq!(hop(&session, 45_000), 2);
        } else {
            // Bucket start, bucket, directory chunk, page. The directory
            // chunk is then cached, so a later read saves that round.
            assert_eq!(hop(&session, 300), 4);
            assert!(hop(&session, 45_000) <= 3);
        }
    }
}

#[test]
fn a_step_is_pending_until_its_ranges_are_fetched() {
    // The operation is a pure function of the cache: driving it by hand
    // gives the same answer as the session's driver.
    let (names, _, bytes, _) = social(2_000, Order::Given);
    let (session, seg) = open(bytes, &OpenOptions::default());
    let key = KeyRef::Bytes(names[77].as_bytes());
    let mut rounds = 0;
    let got = session
        .run(|ctx| {
            let step = seg.lookup(ctx, "person", key)?;
            if step == Step::Pending {
                rounds += 1;
            }
            Ok(step)
        })
        .unwrap();
    assert_eq!(got, Some(77));
    assert!((1..=2).contains(&rounds));
}
