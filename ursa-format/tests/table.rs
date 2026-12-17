//! The table layer against the reference model: deltas merged on read,
//! commits and conflicts, time travel, compaction, rebuild, diff, garbage
//! collection.

mod common;

use std::collections::HashMap;
use std::sync::Arc;

use common::{Model, Rng};
use serde_json::{json, Value};
use ursa_format::graph::Order;
use ursa_format::io::Session;
use ursa_format::keys::Key;
use ursa_format::store::{DirStore, MemStore, Store};
use ursa_format::table::{diff, manifest_name, materialize, resolve, Manifest, Table, LATEST};
use ursa_format::view::{Direction, View};
use ursa_format::writer::{write_delta, WriteOptions};
use ursa_format::Error;

fn small_pages() -> WriteOptions {
    WriteOptions {
        page_size: 256,
        key_page_size: 256,
        dir_chunk: 8,
        bucket_records: 16,
        ..WriteOptions::default()
    }
}

/// Check every key, every node's neighbours both ways, and the dead set.
fn check_view(model: &Model, session: &Session, view: &View) {
    assert_eq!(view.n_nodes(), model.n());
    assert_eq!(view.dead(), model.dead());
    for v in 0..model.n() {
        let node = &model.nodes[v as usize];
        let table = &model.tables[node.table].0;
        let got = session
            .run(|ctx| view.lookup(ctx, table, node.key.as_ref()))
            .unwrap();
        assert_eq!(
            got,
            model.lookup(node.table, &node.key),
            "lookup of node {v}"
        );
        assert_eq!(view.table_of(v).unwrap(), table);
    }
    let all: Vec<u32> = (0..model.n()).collect();
    let mut keys = Vec::new();
    session
        .run(|ctx| view.keys_of(ctx, &all, &mut keys))
        .unwrap();
    for (v, k) in keys.iter().enumerate() {
        assert_eq!(k, &model.nodes[v].key);
    }
    for (et, (name, _, _)) in model.edge_tables.iter().enumerate() {
        let t = view.edge_table(name).unwrap();
        for v in 0..model.n() {
            for (dir, want) in [
                (Direction::Out, model.out(et, v)),
                (Direction::In, model.inc(et, v)),
            ] {
                let mut got = Vec::new();
                session
                    .run(|ctx| view.neighbors(ctx, t, dir, v, &mut got))
                    .unwrap();
                assert_eq!(got, want, "{name} {dir:?} of {v}");
            }
        }
    }
}

fn open<S: Store>(table: &Table<S>, m: &Manifest, id: u64) -> (Session, View) {
    let mut session = Session::new();
    let view = table
        .open(m.snapshot(id).unwrap(), &mut session, false)
        .unwrap();
    (session, view)
}

#[test]
fn deltas_merge_on_read_and_compaction_equals_a_fresh_build() {
    for seed in [1u64, 2, 3] {
        let mut rng = Rng(seed);
        let mut model = Model::random(&mut rng, 120, 900);
        let opts = small_pages();
        let table = Table::new(MemStore::new());
        let mut manifest = table
            .create(
                model.write(&opts),
                "t",
                1000,
                json!({"note": "test"}),
                Value::Null,
            )
            .unwrap();
        let mut history: Vec<(u64, Model)> = vec![(manifest.current, model.clone())];

        for step in 0..12u64 {
            // Each commit starts from the table as a new process finds it.
            manifest = table.latest().unwrap();
            let (session, view) = open(&table, &manifest, manifest.current);
            let change = model.random_change(&mut rng, 6 + step);
            let delta = resolve(&session, &view, &change).unwrap();
            let bytes = write_delta(&delta, &opts).unwrap();
            manifest = table
                .append(&manifest, bytes, 1000 + step, Value::Null)
                .unwrap();
            history.push((manifest.current, model.clone()));

            let (session, view) = open(&table, &manifest, manifest.current);
            assert_eq!(view.segments().len() as u64, step + 2);
            check_view(&model, &session, &view);
        }

        // Time travel: every snapshot still reads as the graph it was.
        for (id, then) in history.iter().step_by(4) {
            let (session, view) = open(&table, &manifest, *id);
            check_view(then, &session, &view);
        }
        assert_eq!(manifest.snapshot_at(1003).unwrap().id, history[4].0);

        // Diff between two snapshots, against the models' difference. The
        // two views are opened in one session.
        let (old_id, old_model) = &history[3];
        let mut session = Session::new();
        let old = table
            .open(manifest.snapshot(*old_id).unwrap(), &mut session, false)
            .unwrap();
        let new = table
            .open(manifest.current().unwrap(), &mut session, false)
            .unwrap();
        for (et, (name, _, _)) in model.edge_tables.iter().enumerate() {
            let before = session.stats();
            let got = diff(&session, &old, &new, name).unwrap();
            let read = session.stats().since(&before).bytes;
            let count = |edges: &[(u32, u32)]| {
                let mut m: HashMap<(u32, u32), i64> = HashMap::new();
                for e in edges {
                    *m.entry(*e).or_default() += 1;
                }
                m
            };
            let (a, b) = (count(&old_model.edges[et]), count(&model.edges[et]));
            let mut added = Vec::new();
            let mut removed = Vec::new();
            for (e, &n) in &b {
                for _ in 0..(n - a.get(e).copied().unwrap_or(0)).max(0) {
                    added.push(*e);
                }
            }
            for (e, &n) in &a {
                for _ in 0..(n - b.get(e).copied().unwrap_or(0)).max(0) {
                    removed.push(*e);
                }
            }
            added.sort_unstable();
            removed.sort_unstable();
            assert_eq!(got.added, added, "{name} added");
            assert_eq!(got.removed, removed, "{name} removed");
            assert!(read > 0 || (added.is_empty() && removed.is_empty()));
        }

        // Compaction: the same graph and ids as one base, byte for byte the
        // file a build from scratch writes.
        let (session, view) = open(&table, &manifest, manifest.current);
        let whole = materialize(&session, &view).unwrap();
        let base = whole.write_base(&opts).unwrap();
        assert_eq!(base, model.write(&opts), "compaction equals a fresh build");
        manifest = table.replace(&manifest, base, "compact", 2000).unwrap();
        let (session, view) = open(&table, &manifest, manifest.current);
        assert_eq!(view.segments().len(), 1);
        check_view(&model, &session, &view);

        // More changes on top of the compacted base, dead ids and all.
        for step in 0..3u64 {
            let (session, view) = open(&table, &manifest, manifest.current);
            let change = model.random_change(&mut rng, 8);
            let delta = resolve(&session, &view, &change).unwrap();
            manifest = table
                .append(
                    &manifest,
                    write_delta(&delta, &opts).unwrap(),
                    3000 + step,
                    Value::Null,
                )
                .unwrap();
        }
        let (session, view) = open(&table, &manifest, manifest.current);
        check_view(&model, &session, &view);

        // Rebuild: a new id epoch, dead ids gone, nodes reordered. The
        // graph is the same by key.
        let whole = materialize(&session, &view).unwrap();
        let (fresh, new_of_old) = whole.reordered(Order::InDegree).unwrap();
        let before = manifest.current;
        manifest = table
            .replace(&manifest, fresh.write_base(&opts).unwrap(), "rebuild", 4000)
            .unwrap();
        let (session, view) = open(&table, &manifest, manifest.current);
        assert_eq!(view.epoch(), 1);
        assert_eq!(view.n_nodes() as usize, model.keys().len());
        assert!(view.dead().is_empty());
        for ((table_name, key), &old) in &model.keys() {
            let new = session
                .run(|ctx| view.lookup(ctx, table_name, key.as_ref()))
                .unwrap()
                .unwrap();
            assert_eq!(new, new_of_old[old as usize]);
        }
        for (et, (name, _, _)) in model.edge_tables.iter().enumerate() {
            let t = view.edge_table(name).unwrap();
            for old in 0..model.n() {
                if !model.nodes[old as usize].alive {
                    assert_eq!(new_of_old[old as usize], u32::MAX);
                    continue;
                }
                let mut got = Vec::new();
                session
                    .run(|ctx| {
                        view.neighbors(ctx, t, Direction::Out, new_of_old[old as usize], &mut got)
                    })
                    .unwrap();
                let mut want: Vec<u32> = model
                    .out(et, old)
                    .iter()
                    .map(|&u| new_of_old[u as usize])
                    .collect();
                want.sort_unstable();
                assert_eq!(got, want);
            }
        }
        // A diff across epochs is refused, not wrong.
        let mut session = Session::new();
        let old = table
            .open(manifest.snapshot(before).unwrap(), &mut session, false)
            .unwrap();
        let new = table
            .open(manifest.current().unwrap(), &mut session, false)
            .unwrap();
        assert!(matches!(
            diff(&session, &old, &new, "follows"),
            Err(Error::Invalid(_))
        ));

        // Expire all but the last snapshot and collect: one data file left,
        // and the table still opens.
        manifest = table.expire(&manifest, 1).unwrap();
        let deleted = table.collect_garbage(&manifest).unwrap();
        assert!(deleted.len() > 10);
        assert_eq!(table.store().list("data/").unwrap().len(), 1);
        assert_eq!(table.store().list("manifests/").unwrap().len(), 1);
        let manifest = table.latest().unwrap();
        let (_, view) = open(&table, &manifest, manifest.current);
        assert_eq!(view.epoch(), 1);
    }
}

#[test]
fn a_snapshot_opens_in_one_round_and_deltas_add_requests_not_rounds() {
    let mut rng = Rng(9);
    let mut model = Model::random(&mut rng, 400, 5000);
    let opts = small_pages();
    let table = Table::new(MemStore::new());
    let mut manifest = table
        .create(model.write(&opts), "t", 0, Value::Null, Value::Null)
        .unwrap();
    let probe = |manifest: &Manifest| {
        let mut session = Session::new();
        let view = table
            .open(manifest.current().unwrap(), &mut session, true)
            .unwrap();
        let opened = session.stats();
        assert_eq!(opened.rounds, 1, "every file's prelude in one round");
        assert_eq!(opened.requests as usize, view.segments().len());
        let t = view.edge_table("follows").unwrap();
        let mut out = Vec::new();
        session
            .run(|ctx| view.neighbors(ctx, t, Direction::Out, 3, &mut out))
            .unwrap();
        session.stats().since(&opened)
    };
    let alone = probe(&manifest);
    assert_eq!((alone.rounds, alone.requests), (1, 1));
    for step in 0..5 {
        let (session, view) = open(&table, &manifest, manifest.current);
        let change = model.random_change(&mut rng, 200);
        let delta = resolve(&session, &view, &change).unwrap();
        manifest = table
            .append(
                &manifest,
                write_delta(&delta, &opts).unwrap(),
                step,
                Value::Null,
            )
            .unwrap();
    }
    let merged = probe(&manifest);
    assert_eq!(merged.rounds, 1, "five deltas, still one round");
    assert!(merged.requests > 1 && merged.requests <= 1 + 2 * 5);
}

#[test]
fn of_two_commits_on_one_parent_one_wins() {
    let mut rng = Rng(4);
    let mut model = Model::random(&mut rng, 50, 200);
    let opts = small_pages();
    let table = Table::new(MemStore::new());
    let parent = table
        .create(model.write(&opts), "t", 0, Value::Null, Value::Null)
        .unwrap();
    let (session, view) = open(&table, &parent, parent.current);
    let mut other = model.clone();
    let a = write_delta(
        &resolve(&session, &view, &model.random_change(&mut rng, 5)).unwrap(),
        &opts,
    )
    .unwrap();
    let b = write_delta(
        &resolve(&session, &view, &other.random_change(&mut rng, 5)).unwrap(),
        &opts,
    )
    .unwrap();
    let b2 = b.clone();

    let won = table.append(&parent, a, 1, Value::Null).unwrap();
    assert!(matches!(
        table.append(&parent, b2, 2, Value::Null),
        Err(Error::Conflict)
    ));
    // The loser reads the table again and builds its change on the winner.
    let now = table.latest().unwrap();
    assert_eq!(now, won);
    let _ = (b, &mut other);

    // A stale or missing hint does not hide a commit.
    table.store().put(LATEST, &parent.encode()).unwrap();
    assert_eq!(table.latest().unwrap(), won);
    table.store().delete(LATEST).unwrap();
    assert_eq!(table.latest().unwrap(), won);
    assert_eq!(table.version(1).unwrap(), parent);
    assert!(table.store().get(&manifest_name(3)).is_err());
}

#[test]
fn racing_writers_on_a_directory_each_get_their_own_version() {
    let dir = std::env::temp_dir().join(format!("ursa-format-race-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Arc::new(DirStore::new(&dir).unwrap());
    let mut rng = Rng(8);
    let model = Model::random(&mut rng, 40, 100);
    let opts = small_pages();
    let table = Table::new(Arc::clone(&store));
    table
        .create(model.write(&opts), "t", 0, Value::Null, Value::Null)
        .unwrap();

    // Eight threads each add one edge, retrying on conflict.
    let threads: Vec<_> = (0..8u64)
        .map(|i| {
            let table = Table::new(Arc::clone(&store));
            let opts = opts.clone();
            let keys: Vec<Key> = model
                .alive_of(0)
                .iter()
                .map(|&v| model.nodes[v as usize].key.clone())
                .collect();
            std::thread::spawn(move || {
                let mut conflicts = 0;
                loop {
                    let manifest = table.latest().unwrap();
                    let mut session = Session::new();
                    let view = table
                        .open(manifest.current().unwrap(), &mut session, false)
                        .unwrap();
                    let change = ursa_format::table::Changes {
                        add_edges: vec![(
                            "follows".into(),
                            keys[i as usize].clone(),
                            keys[i as usize + 1].clone(),
                        )],
                        ..Default::default()
                    };
                    let delta =
                        write_delta(&resolve(&session, &view, &change).unwrap(), &opts).unwrap();
                    match table.append(&manifest, delta, i, Value::Null) {
                        Ok(_) => return conflicts,
                        Err(Error::Conflict) => conflicts += 1,
                        Err(e) => panic!("{e}"),
                    }
                }
            })
        })
        .collect();
    let conflicts: u32 = threads.into_iter().map(|t| t.join().unwrap()).sum();
    let manifest = table.latest().unwrap();
    assert_eq!(
        manifest.version, 9,
        "eight commits after the create ({conflicts} conflicts)"
    );
    assert_eq!(manifest.current().unwrap().files.len(), 9);
    let mut session = Session::new();
    let view = table
        .open(manifest.current().unwrap(), &mut session, false)
        .unwrap();
    let whole = materialize(&session, &view).unwrap();
    assert_eq!(
        whole
            .tables
            .iter()
            .find(|t| t.name == "follows")
            .unwrap()
            .out
            .n_edges(),
        model.edges[0].len() as u64 + 8
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn manifests_round_trip_and_refuse_what_they_do_not_know() {
    let mut rng = Rng(6);
    let model = Model::random(&mut rng, 20, 40);
    let table = Table::new(MemStore::new());
    let m = table
        .create(
            model.write(&small_pages()),
            "an id",
            77,
            json!({"files": []}),
            json!({"graph": "g"}),
        )
        .unwrap();
    assert_eq!(Manifest::decode(&m.encode()).unwrap(), m);
    let mut v: Value = serde_json::from_slice(&m.encode()).unwrap();
    v["later"] = json!(1);
    assert_eq!(
        Manifest::decode(&serde_json::to_vec(&v).unwrap()).unwrap(),
        m
    );
    v["required-features"] = json!(["time-crystals"]);
    assert!(matches!(
        Manifest::decode(&serde_json::to_vec(&v).unwrap()),
        Err(Error::Unsupported(_))
    ));
    v["required-features"] = json!([]);
    v["snapshots"][0]["files"][0]["path"] = json!("../outside");
    assert!(Manifest::decode(&serde_json::to_vec(&v).unwrap()).is_err());
    let good = m.encode();
    for len in 0..good.len() {
        assert!(Manifest::decode(&good[..len]).is_err());
    }
}
