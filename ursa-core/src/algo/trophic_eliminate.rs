//! Gaussian elimination of the nodes with few neighbours from a strong
//! component's equations ([`super::trophic`]), for the components that the
//! iterative solver is slow on: long ways that run both ways, such as a path,
//! a road or a strip of a grid walked to and fro. There a level spreads by a
//! few nodes an iteration, and elimination takes the length out.
//!
//! **What is eliminated.** Taking out a node with `a` nodes in its own
//! equation and `b` equations it is in replaces those `a + b` coefficients by
//! at most `a b`, one from each of the `b` to each of the `a`. Nodes go in
//! order of `a b` (Markowitz 1957), the lowest first, so paths, trees and narrow
//! strips go entirely, and a wide grid shrinks to a much smaller system for the
//! solver ([`Elimination::rest`]), within [`BUDGET`] and [`FILL`]. When few nodes are
//! left ([`FEW`]) they are eliminated too, whatever that costs.
//!
//! **Rounding.** A row's diagonal is its other coefficients and the weight of
//! its edges from outside the component, added up; it is never got by taking
//! one number from another. Then every step adds, multiplies and divides
//! numbers that are not negative, and each level comes out with a small
//! relative error however large the levels are (Grassmann, Taksar and Heyman
//! 1985).

/// The most coefficients an elimination may put in, but for the last [`FEW`]
/// nodes.
const MOST: usize = 1 << 16;

/// The most coefficients put in altogether, for each node and coefficient
/// there was: about what a few hundred iterations of the solver cost.
const BUDGET: usize = 100;

/// Once there are more than so many times the nodes and coefficients there
/// were, the elimination ends: where edges go everywhere, as in a random graph,
/// taking out more nodes only makes an iteration slower. 2 leaves a third fewer
/// nodes of a grid, in twice the memory and no less time.
const FILL: usize = 1;

/// [`BUDGET`] for a [`Factor`].
const FACTOR_BUDGET: usize = 1000;

/// [`FILL`] for a [`Factor`], which is of a much smaller system.
const FACTOR_FILL: usize = 16;

/// A node in a row longer than this is not eliminated, as every such step
/// reads the row.
const LONG: usize = 1024;

/// So many nodes are eliminated to the end.
pub(super) const FEW: usize = 400;

/// Row `v` says `(exit + sum of weights) x(v) = known + sum of weight x(u)`
/// over its `(u, weight)`.
#[derive(Default)]
pub(super) struct Row {
    pub(super) others: Vec<(u32, f64)>,
    /// The weight of its edges from outside the component.
    pub(super) exit: f64,
    pub(super) known: f64,
    /// The part of `known` that is the steps walked and not the levels of the
    /// nodes outside: 1 before any elimination, and at most `known`.
    pub(super) steps: f64,
}

impl Row {
    pub(super) fn diagonal(&self) -> f64 {
        self.exit + self.others.iter().map(|o| o.1).sum::<f64>()
    }
}

pub(super) struct Elimination {
    /// Every row: an eliminated node's as it was then, naming only nodes that
    /// were eliminated later or never.
    rows: Vec<Row>,
    /// The nodes in the order they were eliminated.
    order: Vec<u32>,
    gone: Vec<bool>,
    /// For [`Factor`]: per node eliminated, in that order, how many times its
    /// equation went into each of those it was in.
    shares: Option<Vec<Vec<(u32, f64)>>>,
}

/// The state of an elimination.
struct Work {
    done: Elimination,
    /// The rows each node is in, and perhaps some since eliminated.
    users: Vec<Vec<u32>>,
    /// How many of those are left.
    used: Vec<u32>,
    /// `queue[c]`: nodes whose elimination cost `c` when they were put there.
    queue: Vec<Vec<u32>>,
    /// Working space: 1 more than a node's place in the row being changed.
    place: Vec<u32>,
}

impl Elimination {
    pub(super) fn of(rows: Vec<Row>) -> Elimination {
        Elimination::within(rows, (BUDGET, FILL), None)
    }

    fn within(
        rows: Vec<Row>,
        (budget, fill): (usize, usize),
        shares: Option<Vec<Vec<(u32, f64)>>>,
    ) -> Elimination {
        let n = rows.len();
        let mut users: Vec<Vec<u32>> = vec![Vec::new(); n];
        for (v, row) in rows.iter().enumerate() {
            for &(u, _) in &row.others {
                users[u as usize].push(v as u32);
            }
        }
        let mut work = Work {
            used: users.iter().map(|u| u.len() as u32).collect(),
            users,
            queue: vec![Vec::new(); MOST + 1],
            place: vec![0; n],
            done: Elimination {
                rows,
                order: Vec::with_capacity(n),
                gone: vec![false; n],
                shares,
            },
        };
        for v in 0..n as u32 {
            work.enqueue(v);
        }
        // A cost's queue is read from its start, so that the nodes of a long
        // path go here and there and not from one end.
        let mut read = vec![0; MOST + 1];
        let mut cost = 0;
        let mut live: usize = work.used.iter().map(|&u| u as usize).sum();
        let mut budget = budget * (n + live);
        let most_live = fill * (n + live);
        while cost <= MOST {
            let Some(&v) = work.queue[cost].get(read[cost]) else {
                work.queue[cost].clear();
                read[cost] = 0;
                cost += 1;
                continue;
            };
            read[cost] += 1;
            if !work.done.gone[v as usize] && work.cost(v) == cost && work.in_short_rows(v) {
                if budget < cost || live > most_live {
                    break;
                }
                budget -= cost;
                live -= work.done.rows[v as usize].others.len();
                live -= work.used[v as usize] as usize;
                let (new, least) = work.eliminate(v);
                live += new;
                cost = cost.min(least);
            }
        }
        if n - work.done.order.len() <= FEW {
            for v in 0..n as u32 {
                if !work.done.gone[v as usize] {
                    work.eliminate(v);
                }
            }
        }
        work.done
    }

    /// The nodes left, and their rows, in which they go by their places among
    /// the nodes left.
    pub(super) fn rest(&mut self) -> (Vec<u32>, Vec<Row>) {
        let gone = &self.gone;
        let left: Vec<u32> = (0..gone.len() as u32)
            .filter(|&v| !gone[v as usize])
            .collect();
        let mut place = vec![0; gone.len()];
        for (i, &v) in left.iter().enumerate() {
            place[v as usize] = i as u32;
        }
        let rows = left.iter().map(|&v| {
            let mut row = std::mem::take(&mut self.rows[v as usize]);
            row.others
                .iter_mut()
                .for_each(|o| o.0 = place[o.0 as usize]);
            row
        });
        let rows = rows.collect();
        (left, rows)
    }

    /// Fills in the levels of the nodes eliminated, those of the nodes left
    /// being in `x`.
    pub(super) fn complete(&self, x: &mut [f64]) {
        for &v in self.order.iter().rev() {
            let row = &self.rows[v as usize];
            let sum: f64 = row.others.iter().map(|&(u, w)| w * x[u as usize]).sum();
            x[v as usize] = (row.known + sum) / row.diagonal();
        }
    }
}

/// The elimination of every node, kept to solve the same equations for one
/// known part after another.
pub(super) struct Factor {
    order: Vec<u32>,
    /// `1 / diagonal` of each node of `order` when it was eliminated.
    inverse: Vec<f64>,
    /// The equations each went into, and how many times over; and its own.
    down: Lists,
    up: Lists,
}

/// Lists of `(node, factor)`, one after another.
struct Lists {
    ends: Vec<usize>,
    items: Vec<(u32, f64)>,
}

impl Lists {
    fn of(lists: impl Iterator<Item = Vec<(u32, f64)>>) -> Lists {
        let (mut ends, mut items) = (Vec::new(), Vec::new());
        for list in lists {
            items.extend(list);
            ends.push(items.len());
        }
        Lists { ends, items }
    }

    fn get(&self, i: usize) -> &[(u32, f64)] {
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        &self.items[start..self.ends[i]]
    }
}

impl Factor {
    /// `None` if that puts in too many coefficients.
    pub(super) fn of(rows: Vec<Row>) -> Option<Factor> {
        let n = rows.len();
        let mut all = Elimination::within(
            rows,
            (FACTOR_BUDGET, FACTOR_FILL),
            Some(Vec::with_capacity(n)),
        );
        if all.order.len() < n {
            return None;
        }
        let of = |&v: &u32| 1.0 / all.rows[v as usize].diagonal();
        let inverse = all.order.iter().map(of).collect();
        let down = Lists::of(all.shares.take().into_iter().flatten());
        let own = |&v: &u32| std::mem::take(&mut all.rows[v as usize].others);
        let up = Lists::of(all.order.iter().map(own));
        Some(Factor {
            order: all.order,
            inverse,
            down,
            up,
        })
    }

    /// From the known part of each equation to the solution, in place.
    pub(super) fn solve(&self, x: &mut [f64]) {
        for (i, &v) in self.order.iter().enumerate() {
            let known = x[v as usize];
            for &(w, share) in self.down.get(i) {
                x[w as usize] += share * known;
            }
        }
        for (i, &v) in self.order.iter().enumerate().rev() {
            let own = self.up.get(i).iter();
            let sum: f64 = own.map(|&(u, w)| w * x[u as usize]).sum();
            x[v as usize] = (x[v as usize] + sum) * self.inverse[i];
        }
    }
}

impl Work {
    fn cost(&self, v: u32) -> usize {
        self.done.rows[v as usize].others.len() * self.used[v as usize] as usize
    }

    fn enqueue(&mut self, v: u32) -> usize {
        let cost = self.cost(v);
        if cost <= MOST {
            self.queue[cost].push(v);
        }
        cost
    }

    fn in_short_rows(&self, v: u32) -> bool {
        let rows = &self.done.rows;
        let mut users = self.users[v as usize].iter().map(|&w| w as usize);
        users.all(|w| self.done.gone[w] || rows[w].others.len() <= LONG)
    }

    /// Puts `v`'s equation into those `v` is in. Returns how many coefficients
    /// that made, and the least cost of a node it changed.
    fn eliminate(&mut self, v: u32) -> (usize, usize) {
        let mut new = 0;
        let Elimination {
            rows,
            order,
            gone,
            shares,
        } = &mut self.done;
        gone[v as usize] = true;
        order.push(v);
        let row = std::mem::take(&mut rows[v as usize]);
        let diagonal = row.diagonal();
        let mut users = std::mem::take(&mut self.users[v as usize]);
        users.retain(|&w| !gone[w as usize]);
        let mut given = Vec::with_capacity(if shares.is_some() { users.len() } else { 0 });
        for &w in &users {
            let user = &mut rows[w as usize];
            for (i, &(u, _)) in user.others.iter().enumerate() {
                self.place[u as usize] = i as u32 + 1;
            }
            let at = self.place[v as usize] as usize - 1;
            let share = user.others[at].1 / diagonal;
            if shares.is_some() {
                given.push((w, share));
            }
            user.exit += share * row.exit;
            user.known += share * row.known;
            user.steps += share * row.steps;
            for &(u, weight) in &row.others {
                if u == w {
                    // Back to itself: it is in no diagonal.
                    continue;
                }
                match self.place[u as usize] {
                    0 => {
                        user.others.push((u, share * weight));
                        self.users[u as usize].push(w);
                        self.used[u as usize] += 1;
                        new += 1;
                    }
                    i => user.others[i as usize - 1].1 += share * weight,
                }
            }
            for &(u, _) in &user.others {
                self.place[u as usize] = 0;
            }
            user.others.swap_remove(at);
        }
        if let Some(shares) = shares {
            shares.push(given);
        }
        for &(u, _) in &row.others {
            self.used[u as usize] -= 1;
        }
        // Those whose cost has changed: the nodes in its row, and its users.
        let mut least = usize::MAX;
        for &(u, _) in &row.others {
            least = least.min(self.enqueue(u));
        }
        for w in users {
            least = least.min(self.enqueue(w));
        }
        self.done.rows[v as usize] = row;
        (new, least)
    }
}
