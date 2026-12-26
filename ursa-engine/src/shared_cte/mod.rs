//! A common table expression read more than once, evaluated once
//! (URSA-233, URSA-227).
//!
//! DataFusion puts a CTE's plan in place of each reference to it. A CTE of
//! `random()` read twice was therefore two different tables, and one of
//! `pagerank(g)` ran twice, or as often as nested references multiply.
//!
//! ## When a CTE is shared
//!
//! [`settle`] decides, for each statement, once it is planned. A CTE is
//! evaluated once and shared when it is read more than once **and** either
//!
//! - it is written `AS MATERIALIZED`, or
//! - it holds a volatile function (`random()`, `uuid()`) or a graph
//!   algorithm or traversal, itself or in a CTE it reads.
//!
//! Any other CTE is planned in place of each reference, as before: a filter
//! or a limit on one reference then reaches what the CTE reads. So is one
//! written `AS NOT MATERIALIZED`, whatever it holds, one read once (there is
//! nothing to share), a recursive one, and one whose rows depend on where it
//! is read: on an outer query's row, or on a recursive CTE's working table.
//!
//! References are counted as they will be evaluated: one inside a CTE that is
//! shared counts once however often that CTE is read, and one in the
//! recursive term of a recursive CTE counts as many, as does one in a graph
//! call made for each row of a `LATERAL` join.
//!
//! ## From statement to plan
//!
//! 1. `ursa-sql` marks each CTE's query with an alias of its own ([`Marks`]),
//!    so every copy of its plan says which CTE it is.
//! 2. [`settle`] finds the marks. A CTE to be shared becomes a [`SharedCte`]
//!    node at each reference, all with one id; the marks of the others are
//!    taken out, which leaves the plan DataFusion makes on its own.
//! 3. After the analyzer rules, [`Seal`] hides the CTE's plan from the
//!    optimizer: the node becomes a leaf. Nothing asked of one reference (a
//!    filter, a limit, fewer columns) can then change what another reads.
//! 4. The query planner ([`plan`]) optimizes and plans each CTE by itself,
//!    once, for the columns its readers use between them, and gives every
//!    reference a [`SharedCteExec`] over it ([`exec`]).
//!
//! A graph call in a `LATERAL` join is planned as its query runs, once for
//! each row. The query's evaluations are handed to those plans in the
//! session's configuration, so that every call reads the same rows.
//!
//! A CTE of an algorithm's rows gives them in the algorithm's order where it
//! can, and its readers number them, so that ties under a limit are settled
//! as they are without the CTE (`graph::tie_order`).
//!
//! A view keeps its shared CTEs. Each reference to the view is a table of its
//! own, as in DuckDB, so they get ids of their own ([`freshened`]).

mod exec;
mod node;
mod plan;
mod settle;

pub(crate) use exec::Reveal;
pub use exec::SharedCteExec;
pub use node::SharedCte;
pub(crate) use node::{freshened, is_shared, Seal};
pub(crate) use plan::create_physical_plan;
pub use settle::{settle, Marks};
