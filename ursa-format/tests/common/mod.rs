//! Shared by the integration tests: a seeded random number generator and a
//! plain reference model of a property graph to check the format against.

#![allow(dead_code)]

use std::collections::HashMap;

use ursa_format::graph::Csr;
use ursa_format::io::{MemSource, Session};
use ursa_format::keys::{Key, KeyType, Keys};
use ursa_format::segment::{OpenOptions, Segment};
use ursa_format::table::Changes;
use ursa_format::writer::{write_base, BaseInput, EdgeTable, NodeGroup, WriteOptions};

/// SplitMix64: small, seeded, the same on every machine.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number in `0..n`.
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }

    pub fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

#[derive(Debug, Clone)]
pub struct Node {
    pub table: usize,
    pub key: Key,
    pub alive: bool,
}

/// A property graph held the simplest way there is.
#[derive(Debug, Clone)]
pub struct Model {
    /// Vertex tables: name and key type.
    pub tables: Vec<(String, KeyType)>,
    /// Edge tables: name, source table, destination table.
    pub edge_tables: Vec<(String, usize, usize)>,
    pub nodes: Vec<Node>,
    /// Per edge table, its edges, a parallel edge once per copy. Only
    /// between live nodes.
    pub edges: Vec<Vec<(u32, u32)>>,
    next_key: i64,
}

impl Model {
    /// Two vertex tables (integer and string keys) and three edge tables.
    pub fn new() -> Model {
        Model {
            tables: vec![
                ("person".into(), KeyType::Int64),
                ("tag".into(), KeyType::Bytes),
            ],
            edge_tables: vec![
                ("follows".into(), 0, 0),
                ("likes".into(), 0, 1),
                ("related".into(), 1, 1),
            ],
            nodes: Vec::new(),
            edges: vec![Vec::new(); 3],
            next_key: 0,
        }
    }

    /// A key no node of `table` has had.
    pub fn fresh_key(&mut self, table: usize) -> Key {
        self.next_key += 1;
        match self.tables[table].1 {
            // Spread out and signed, to exercise the hash and the order.
            KeyType::Int64 => Key::Int(
                (self.next_key * 7919 - 40_000) * if self.next_key % 3 == 0 { -1 } else { 1 },
            ),
            KeyType::Bytes => Key::Bytes(
                format!(
                    "tag:{:05x}/{}",
                    self.next_key,
                    "x".repeat((self.next_key % 23) as usize)
                )
                .into_bytes(),
            ),
        }
    }

    pub fn add_node(&mut self, table: usize) -> u32 {
        let key = self.fresh_key(table);
        self.nodes.push(Node {
            table,
            key,
            alive: true,
        });
        (self.nodes.len() - 1) as u32
    }

    pub fn n(&self) -> u32 {
        self.nodes.len() as u32
    }

    pub fn alive_of(&self, table: usize) -> Vec<u32> {
        (0..self.n())
            .filter(|&v| self.nodes[v as usize].alive && self.nodes[v as usize].table == table)
            .collect()
    }

    pub fn out(&self, et: usize, v: u32) -> Vec<u32> {
        let mut o: Vec<u32> = self.edges[et]
            .iter()
            .filter(|e| e.0 == v)
            .map(|e| e.1)
            .collect();
        o.sort_unstable();
        o
    }

    pub fn inc(&self, et: usize, v: u32) -> Vec<u32> {
        let mut o: Vec<u32> = self.edges[et]
            .iter()
            .filter(|e| e.1 == v)
            .map(|e| e.0)
            .collect();
        o.sort_unstable();
        o
    }

    /// The live node of `key`.
    pub fn lookup(&self, table: usize, key: &Key) -> Option<u32> {
        (0..self.n()).find(|&v| {
            let n = &self.nodes[v as usize];
            n.alive && n.table == table && &n.key == key
        })
    }

    pub fn kill(&mut self, v: u32) {
        self.nodes[v as usize].alive = false;
        for e in &mut self.edges {
            e.retain(|&(s, d)| s != v && d != v);
        }
    }

    /// Fill with `n` nodes and about `m` edges.
    pub fn random(rng: &mut Rng, n: u32, m: u32) -> Model {
        let mut g = Model::new();
        // Each table's nodes together, as a fresh build has them.
        let people = n - n / 3;
        for _ in 0..people {
            g.add_node(0);
        }
        for _ in people..n {
            g.add_node(1);
        }
        for _ in 0..m {
            let et = rng.below(3) as usize;
            g.random_edge(rng, et, true);
        }
        g
    }

    /// Add a random edge of `et`, sometimes a copy of one that is there or
    /// a self-loop; `None` if the tables have no nodes.
    pub fn random_edge(&mut self, rng: &mut Rng, et: usize, apply: bool) -> Option<(u32, u32)> {
        let (st, dt) = (self.edge_tables[et].1, self.edge_tables[et].2);
        let (src, dst) = (self.alive_of(st), self.alive_of(dt));
        if src.is_empty() || dst.is_empty() {
            return None;
        }
        let e = if rng.chance(10) && !self.edges[et].is_empty() {
            self.edges[et][rng.below(self.edges[et].len() as u64) as usize]
        } else {
            // Skewed: low ids are popular.
            let pick = |rng: &mut Rng, of: &[u32]| {
                let r = rng.below(of.len() as u64).min(rng.below(of.len() as u64));
                of[r as usize]
            };
            (pick(rng, &src), pick(rng, &dst))
        };
        if apply {
            self.edges[et].push(e);
        }
        Some(e)
    }

    /// The node groups: runs of consecutive ids of one table.
    pub fn groups(&self) -> Vec<NodeGroup> {
        let mut out: Vec<NodeGroup> = Vec::new();
        for n in &self.nodes {
            let name = &self.tables[n.table].0;
            match out.last_mut() {
                Some(g) if &g.table == name => g.keys.push(n.key.as_ref()).unwrap(),
                _ => {
                    let mut keys = Keys::empty(self.tables[n.table].1);
                    keys.push(n.key.as_ref()).unwrap();
                    out.push(NodeGroup {
                        table: name.clone(),
                        keys,
                    });
                }
            }
        }
        out
    }

    pub fn dead(&self) -> Vec<u32> {
        (0..self.n())
            .filter(|&v| !self.nodes[v as usize].alive)
            .collect()
    }

    pub fn csr(&self, et: usize) -> Csr {
        Csr::from_edges(self.n(), &self.edges[et]).unwrap()
    }

    /// The base segment of the model, built from scratch.
    pub fn write(&self, opts: &WriteOptions) -> Vec<u8> {
        let out: Vec<Csr> = (0..self.edge_tables.len()).map(|et| self.csr(et)).collect();
        let inc: Vec<Csr> = out.iter().map(Csr::transpose).collect();
        let input = BaseInput {
            groups: self.groups(),
            dead: self.dead(),
            edge_tables: self
                .edge_tables
                .iter()
                .enumerate()
                .map(|(i, (name, s, d))| EdgeTable {
                    name: name.clone(),
                    source: self.tables[*s].0.clone(),
                    destination: self.tables[*d].0.clone(),
                    out: &out[i],
                    in_: Some(&inc[i]),
                    columns: vec![],
                })
                .collect(),
            columns: Vec::new(),
        };
        write_base(&input, opts).unwrap()
    }

    /// Make a random change, apply it to the model, and return it by key.
    pub fn random_change(&mut self, rng: &mut Rng, size: u64) -> Changes {
        let mut c = Changes::default();
        let key = |g: &Model, v: u32| g.nodes[v as usize].key.clone();
        // Deleted edges first (they apply first): copies that exist, and
        // now and then one that does not.
        for _ in 0..rng.below(size + 1) {
            let et = rng.below(3) as usize;
            let (st, dt) = (self.edge_tables[et].1, self.edge_tables[et].2);
            let name = self.edge_tables[et].0.clone();
            if rng.chance(85) && !self.edges[et].is_empty() {
                let i = rng.below(self.edges[et].len() as u64) as usize;
                let (s, d) = self.edges[et].swap_remove(i);
                c.del_edges.push((name, key(self, s), key(self, d)));
            } else if let Some((s, d)) = self.random_edge(rng, et, false) {
                // Delete one copy if there is one; nothing happens if not.
                if let Some(i) = self.edges[et].iter().position(|&e| e == (s, d)) {
                    self.edges[et].swap_remove(i);
                }
                let _ = (st, dt);
                c.del_edges.push((name, key(self, s), key(self, d)));
            }
        }
        // New nodes.
        for _ in 0..rng.below(size / 2 + 1) {
            let t = rng.below(2) as usize;
            let v = self.add_node(t);
            c.add_nodes.push((self.tables[t].0.clone(), key(self, v)));
        }
        // New edges, the new nodes among their ends.
        for _ in 0..rng.below(2 * size + 1) {
            let et = rng.below(3) as usize;
            if let Some((s, d)) = self.random_edge(rng, et, true) {
                c.add_edges
                    .push((self.edge_tables[et].0.clone(), key(self, s), key(self, d)));
            }
        }
        // Deleted nodes, last.
        for _ in 0..rng.below(size / 4 + 1) {
            let t = rng.below(2) as usize;
            let alive = self.alive_of(t);
            if alive.len() > 2 {
                let v = alive[rng.below(alive.len() as u64) as usize];
                if !c.del_nodes.iter().any(|(_, k)| k == &key(self, v)) {
                    c.del_nodes.push((self.tables[t].0.clone(), key(self, v)));
                    self.kill(v);
                }
            }
        }
        c
    }

    /// Every live node's key, by table name.
    pub fn keys(&self) -> HashMap<(String, Key), u32> {
        (0..self.n())
            .filter(|&v| self.nodes[v as usize].alive)
            .map(|v| {
                let n = &self.nodes[v as usize];
                ((self.tables[n.table].0.clone(), n.key.clone()), v)
            })
            .collect()
    }
}

/// Open `bytes` as a segment in a new session.
pub fn open(bytes: Vec<u8>, opts: &OpenOptions) -> (Session, Segment) {
    let mut session = Session::new();
    let file = session.add_file(MemSource::new(bytes));
    let segment = session.run(|ctx| Segment::open(ctx, file, opts)).unwrap();
    (session, segment)
}
