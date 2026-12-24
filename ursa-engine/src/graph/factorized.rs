//! Counting a match without listing it (URSA-146): factorized joins.
//!
//! `SELECT count(*) FROM GRAPH_TABLE (g MATCH (a)-[]->(b)-[]->(c) …)` is
//! planned as a chain of joins, so counting the matches lists every one:
//! 7.07 billion two-edge paths on a 5M-edge R-MAT graph, three minutes. The
//! count is `Σ_b in(b) · out(b)`, a sum over nodes. [`FactorizedCount`]
//! rewrites the count into that sum, as DuckPGQ's `FactorizedJoinOptimizer`
//! does (Groß, ten Wolde and Boncz, CIDR 2025): when nothing above a join reads
//! more than its keys, each side is replaced by its rows counted per key, and
//! the join of the two counted sides multiplies the counts.
//!
//! ## The rewrite
//!
//! For an inner equi-join `L ⋈ R` on `l = r` with no other condition, and
//! keys `K` (the columns grouped by above, each from one side),
//!
//! ```text
//! SELECT K, count(*) FROM L ⋈ R GROUP BY K
//!   =  SELECT K, sum(cL · cR)
//!      FROM (SELECT K_L, l, count(*) AS cL FROM L GROUP BY K_L, l)
//!         ⋈ (SELECT K_R, r, count(*) AS cR FROM R GROUP BY K_R, r)  ON l = r
//!      GROUP BY K
//! ```
//!
//! which is exact: each row of `L` meets each row of `R` with the same key,
//! and a null key meets nothing on either side. The counted sides are counted
//! the same way when they are joins themselves, so a chain of `k` edges costs
//! `k` passes over the edges and a join of per-node counts, whatever the
//! number of paths. A `UNION ALL` (an undirected edge's two orientations) is
//! counted branch by branch and the counts added. Projections and aliases are
//! looked through; anything else (a filter, a join with another condition, a
//! path search) is counted as it is, by one `GROUP BY` over its rows.
//!
//! ## When
//!
//! Only for an aggregate of nothing but `count(*)`, grouped by columns or by
//! nothing, over a `GRAPH_TABLE` match (its [`SchemaMetadataNode`]) with a
//! join in it. The rows, their values and their types are the same; with no
//! `GROUP BY`, a count of no matches is 0, as `count(*)` gives. Plain SQL
//! joins are left as they are: counting a join whose key is unique on one side
//! (a fact table against a dimension) gains nothing, and pays the extra
//! grouping.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use datafusion::catalog::default_table_source::source_as_provider;
use datafusion::common::metadata::FieldMetadata;
use datafusion::common::tree_node::{Transformed, TreeNode};
use datafusion::common::{Column, DFSchema, NullEquality, Result};
use datafusion::functions::core::expr_fn::coalesce;
use datafusion::functions_aggregate::count::count;
use datafusion::functions_aggregate::sum::sum;
use datafusion::logical_expr::expr::AggregateFunction;
use datafusion::logical_expr::{
    col, lit, Aggregate, Expr, Extension, Join, JoinType, LogicalPlan, LogicalPlanBuilder,
    Projection, SubqueryAlias, Union,
};
use datafusion::optimizer::{ApplyOrder, OptimizerConfig, OptimizerRule};

use super::schema_metadata::SchemaMetadataNode;

/// The logical optimizer rule (see the module docs).
#[derive(Debug, Default)]
pub struct FactorizedCount;

impl OptimizerRule for FactorizedCount {
    fn name(&self) -> &str {
        "ursa_factorized_count"
    }

    fn apply_order(&self) -> Option<ApplyOrder> {
        Some(ApplyOrder::TopDown)
    }

    fn rewrite(
        &self,
        plan: LogicalPlan,
        _config: &dyn OptimizerConfig,
    ) -> Result<Transformed<LogicalPlan>> {
        let LogicalPlan::Aggregate(aggregate) = &plan else {
            return Ok(Transformed::no(plan));
        };
        match rewrite_count(aggregate)? {
            Some(rewritten) => Ok(Transformed::yes(rewritten)),
            None => Ok(Transformed::no(plan)),
        }
    }
}

/// `aggregate` counted by [`counted`], if it is a count over a match with a join.
fn rewrite_count(aggregate: &Aggregate) -> Result<Option<LogicalPlan>> {
    if aggregate.aggr_expr.is_empty() || !aggregate.aggr_expr.iter().all(is_count_star) {
        return Ok(None);
    }
    // Plain columns, and no grouping sets.
    if !aggregate
        .group_expr
        .iter()
        .all(|e| matches!(e, Expr::Column(_)))
    {
        return Ok(None);
    }
    if !(over_a_match(&aggregate.input) && has_join(&aggregate.input)) {
        return Ok(None);
    }
    let names = Names::default();
    let counted = counted(&aggregate.input, &aggregate.group_expr, &names)?.grouped(&names)?;
    let keys: Vec<Expr> = counted.keys.iter().map(|k| col(k.as_str())).collect();
    let n = counted.weight();
    in_place_of(aggregate, counted.plan, keys, n).map(Some)
}

/// `plan`, which has a row per group of `aggregate` (an aggregate of nothing
/// but `count(*)`), as `aggregate`: its schema, with each group column from
/// `keys` and each count from `n`, expressions over `plan`.
pub(super) fn in_place_of(
    aggregate: &Aggregate,
    plan: LogicalPlan,
    keys: Vec<Expr>,
    n: Expr,
) -> Result<LogicalPlan> {
    let out = aggregate.schema.as_ref();
    // Each column as it was: its name, qualifier and metadata (a node's
    // provenance), and a count that is never null.
    let field_metadata = |field: &datafusion::arrow::datatypes::Field| {
        (!field.metadata().is_empty()).then(|| FieldMetadata::from(field))
    };
    let mut exprs = Vec::with_capacity(out.fields().len());
    for (i, key) in keys.into_iter().enumerate() {
        let (qualifier, field) = out.qualified_field(i);
        exprs.push(key.alias_qualified_with_metadata(
            qualifier.cloned(),
            field.name(),
            field_metadata(field),
        ));
    }
    for i in aggregate.group_expr.len()..out.fields().len() {
        let (qualifier, field) = out.qualified_field(i);
        // With no GROUP BY, one row even over no matches: a count of 0.
        let n = coalesce(vec![n.clone(), lit(0i64)]);
        exprs.push(n.alias_qualified_with_metadata(
            qualifier.cloned(),
            field.name(),
            field_metadata(field),
        ));
    }
    let plan = LogicalPlanBuilder::from(plan).project(exprs)?.build()?;
    if out.metadata().is_empty() {
        return Ok(plan);
    }
    // The schema's own metadata too (the match's `ursa.pattern`).
    let metadata = out
        .metadata()
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let node = SchemaMetadataNode::try_new(Arc::new(plan), metadata)?;
    Ok(LogicalPlan::Extension(Extension {
        node: Arc::new(node),
    }))
}

/// Whether `e` is `count(*)` (DataFusion's `count(Int64(1))`): no
/// `DISTINCT`, filter or order, and a literal that is not null.
pub(super) fn is_count_star(e: &Expr) -> bool {
    let e = match e {
        Expr::Alias(alias) => alias.expr.as_ref(),
        e => e,
    };
    let Expr::AggregateFunction(AggregateFunction { func, params }) = e else {
        return false;
    };
    func.name() == "count"
        && !params.distinct
        && params.filter.is_none()
        && params.order_by.is_empty()
        && matches!(params.args.as_slice(), [Expr::Literal(v, _)] if !v.is_null())
}

/// Whether `plan`, looked into through the nodes that keep its rows, is a
/// `GRAPH_TABLE` match.
fn over_a_match(plan: &LogicalPlan) -> bool {
    match plan {
        LogicalPlan::Projection(p) => over_a_match(&p.input),
        LogicalPlan::SubqueryAlias(s) => over_a_match(&s.input),
        LogicalPlan::Extension(Extension { node }) => node
            .as_any()
            .downcast_ref::<SchemaMetadataNode>()
            .is_some_and(|m| m.metadata.contains_key(super::provenance::PATTERN)),
        _ => false,
    }
}

/// Whether `plan`, looked into as [`counted`] does, has a join of many rows
/// to many: the only kind counting per key gains on.
fn has_join(plan: &LogicalPlan) -> bool {
    match plan {
        LogicalPlan::Join(join) if factorizable(join) => {
            !(join.on.len() == 1
                && (unique_on(&join.left, &join.on[0].0) || unique_on(&join.right, &join.on[0].1)))
                || has_join(&join.left)
                || has_join(&join.right)
        }
        LogicalPlan::Projection(Projection { input, .. })
        | LogicalPlan::SubqueryAlias(SubqueryAlias { input, .. }) => has_join(input),
        LogicalPlan::Union(Union { inputs, .. }) => inputs.iter().any(|i| has_join(i)),
        LogicalPlan::Extension(Extension { node }) => node
            .as_any()
            .downcast_ref::<SchemaMetadataNode>()
            .is_some_and(|m| has_join(&m.input)),
        _ => false,
    }
}

/// Whether each value of `key`, an expression over `plan`'s schema, is in
/// at most one row of `plan`: `plan` is a node's vertex table (read as
/// [`super::vertex_keys::unique_keys`] makes it, whose key identifies one row)
/// or some of its rows, and `key` is its key.
fn unique_on(plan: &LogicalPlan, key: &Expr) -> bool {
    let Expr::Column(c) = key else {
        return false;
    };
    let Ok(i) = plan.schema().index_of_column(c) else {
        return false;
    };
    let mut plan = plan;
    let mut i = i;
    loop {
        match plan {
            LogicalPlan::SubqueryAlias(s) => plan = &s.input,
            LogicalPlan::Filter(f) => plan = &f.input,
            LogicalPlan::Projection(p) => match &p.expr[i].clone().unalias() {
                Expr::Column(c) => match p.input.schema().index_of_column(c) {
                    Ok(j) => {
                        i = j;
                        plan = &p.input;
                    }
                    Err(_) => return false,
                },
                _ => return false,
            },
            LogicalPlan::TableScan(scan) => {
                let Ok(provider) = source_as_provider(&scan.source) else {
                    return false;
                };
                let Some(key) = super::vertex_keys::unique_key_of(provider.as_ref()) else {
                    return false;
                };
                return scan.projected_schema.field(i).name() == key;
            }
            _ => return false,
        }
    }
}

/// Whether `join` counts as the product of its sides' counts.
fn factorizable(join: &Join) -> bool {
    join.join_type == JoinType::Inner
        && join.filter.is_none()
        && !join.on.is_empty()
        && join.null_equality == NullEquality::NullEqualsNothing
        && !join.null_aware
}

/// Fresh column names for one rewrite.
#[derive(Default)]
struct Names(AtomicUsize);

impl Names {
    fn key(&self) -> String {
        format!("__ursa_fk{}", self.0.fetch_add(1, Ordering::Relaxed))
    }
    fn count(&self) -> String {
        format!("__ursa_fc{}", self.0.fetch_add(1, Ordering::Relaxed))
    }
}

/// A relation whose rows, each `count` times over (once each without a
/// count), are `SELECT keys FROM plan`'s: its columns are `keys`
/// (unqualified, named as [`Counted::keys`] says, one per key given) and the
/// count. A key need not be in one row only.
struct Counted {
    plan: LogicalPlan,
    keys: Vec<String>,
    count: Option<String>,
}

impl Counted {
    /// The count of each row, as an expression.
    fn weight(&self) -> Expr {
        match &self.count {
            Some(c) => col(c.as_str()),
            None => lit(1i64),
        }
    }

    /// The same rows counted once per distinct key: `GROUP BY keys`.
    fn grouped(self, names: &Names) -> Result<Counted> {
        let keys: Vec<Expr> = self.keys.iter().map(|k| col(k.as_str())).collect();
        let weight = match &self.count {
            Some(c) => sum(col(c.as_str())),
            None => count(lit(1i64)),
        };
        regroup(self.plan, &keys, weight, names)
    }
}

/// `plan` with its rows given as [`Counted`] per `keys`, expressions over its
/// schema (see the module docs).
fn counted(plan: &LogicalPlan, keys: &[Expr], names: &Names) -> Result<Counted> {
    match plan {
        LogicalPlan::Projection(p) => {
            let keys = keys
                .iter()
                .map(|k| through(k, p.schema.as_ref(), |i| p.expr[i].clone().unalias()))
                .collect::<Result<Vec<_>>>()?;
            counted(&p.input, &keys, names)
        }
        LogicalPlan::SubqueryAlias(s) => {
            let keys = by_position(keys, s.schema.as_ref(), s.input.schema())?;
            counted(&s.input, &keys, names)
        }
        LogicalPlan::Extension(Extension { node })
            if node.as_any().downcast_ref::<SchemaMetadataNode>().is_some() =>
        {
            let input = &node.inputs()[0];
            let keys = by_position(keys, node.schema().as_ref(), input.schema())?;
            counted(input, &keys, names)
        }
        LogicalPlan::Join(join) if factorizable(join) => counted_join(plan, join, keys, names),
        LogicalPlan::Union(union) => counted_union(union, keys, names),
        _ => rows_of(plan, keys, names),
    }
}

/// `plan`'s rows as they are, once each, with only `keys`.
fn rows_of(plan: &LogicalPlan, keys: &[Expr], names: &Names) -> Result<Counted> {
    let key_names: Vec<String> = keys.iter().map(|_| names.key()).collect();
    let exprs: Vec<Expr> = keys
        .iter()
        .zip(&key_names)
        .map(|(k, n)| k.clone().alias(n))
        .collect();
    let plan = LogicalPlanBuilder::from(plan.clone())
        .project(exprs)?
        .build()?;
    Ok(Counted {
        plan,
        keys: key_names,
        count: None,
    })
}

/// A factorizable join: its sides' rows joined, a side first counted per
/// key when the join is many to many (see the module docs).
fn counted_join(plan: &LogicalPlan, join: &Join, keys: &[Expr], names: &Names) -> Result<Counted> {
    if let Some(filtered) = as_semi_join(join, keys)? {
        return counted(&filtered.0, &filtered.1, names);
    }
    let left = join.left.schema();
    let right = join.right.schema();
    // Each key from one side, or the join's rows are taken as they are.
    let mut sides = Vec::with_capacity(keys.len());
    for k in keys {
        let columns = k.column_refs();
        if columns.iter().all(|c| left.has_column(c)) {
            sides.push(true);
        } else if columns.iter().all(|c| right.has_column(c)) {
            sides.push(false);
        } else {
            return rows_of(plan, keys, names);
        }
    }
    let mut left_keys: Vec<Expr> = join.on.iter().map(|(l, _)| l.clone()).collect();
    let mut right_keys: Vec<Expr> = join.on.iter().map(|(_, r)| r.clone()).collect();
    let on = join.on.len();
    let mut at = Vec::with_capacity(keys.len());
    for (k, &is_left) in keys.iter().zip(&sides) {
        let list = if is_left {
            &mut left_keys
        } else {
            &mut right_keys
        };
        at.push(list.len());
        list.push(k.clone());
    }
    let mut l = counted(&join.left, &left_keys, names)?;
    let mut r = counted(&join.right, &right_keys, names)?;
    // Many rows to many: count a side per join key first, so the join has
    // at most a row per row of the other side. A side whose only keys are
    // the join's is counted (it shrinks to a row per join key); if neither
    // is, both are.
    let unique =
        on == 1 && (unique_on(&join.left, &join.on[0].0) || unique_on(&join.right, &join.on[0].1));
    if !unique {
        let (l_only, r_only) = (left_keys.len() == on, right_keys.len() == on);
        if l_only || !r_only {
            l = l.grouped(names)?;
        }
        if r_only || !l_only {
            r = r.grouped(names)?;
        }
    }
    let count = match (&l.count, &r.count) {
        (None, None) => None,
        _ => Some(names.count()),
    };
    let joined = LogicalPlanBuilder::from(l.plan.clone())
        .join_with_expr_keys(
            r.plan.clone(),
            JoinType::Inner,
            (
                l.keys[..on]
                    .iter()
                    .map(|n| col(n.as_str()))
                    .collect::<Vec<_>>(),
                r.keys[..on]
                    .iter()
                    .map(|n| col(n.as_str()))
                    .collect::<Vec<_>>(),
            ),
            None,
        )?
        .build()?;
    let key_names: Vec<String> = keys.iter().map(|_| names.key()).collect();
    let mut exprs: Vec<Expr> = sides
        .iter()
        .zip(&at)
        .zip(&key_names)
        .map(|((&is_left, &i), n)| {
            let name = if is_left { &l.keys[i] } else { &r.keys[i] };
            col(name.as_str()).alias(n)
        })
        .collect();
    if let Some(c) = &count {
        exprs.push((l.weight() * r.weight()).alias(c));
    }
    let plan = LogicalPlanBuilder::from(joined).project(exprs)?.build()?;
    Ok(Counted {
        plan,
        keys: key_names,
        count,
    })
}

/// A join to a node's vertex table that only keeps the rows whose end is a
/// node (`(…)-[e]->(b)`, `b` read for nothing but its key) as that: the
/// other side with a semi join to the table's keys, pushed down to the
/// relation that has the end (see [`semi`]), when no key is asked of the
/// table. The rows and their keys are the same; the vertex table then no longer sits between two edges,
/// so the join of the edges can be counted per node. `None` if `join` is
/// not one.
fn as_semi_join(join: &Join, keys: &[Expr]) -> Result<Option<(LogicalPlan, Vec<Expr>)>> {
    let [(l, r)] = join.on.as_slice() else {
        return Ok(None);
    };
    let (node, node_key, other, other_key) = if unique_on(&join.right, r) {
        (&join.right, r, &join.left, l)
    } else if unique_on(&join.left, l) {
        (&join.left, l, &join.right, r)
    } else {
        return Ok(None);
    };
    // Every key from the other side: a key of the node's stays a join, whose
    // column is the node's own (its type and nullability with it).
    if !keys
        .iter()
        .all(|k| k.column_refs().iter().all(|c| other.schema().has_column(c)))
    {
        return Ok(None);
    }
    let mapped = keys.to_vec();
    let node_keys = LogicalPlanBuilder::from(node.as_ref().clone())
        .project(vec![node_key.clone()])?
        .build()?;
    let filtered = semi(other, other_key, &node_keys)?;
    Ok(Some((filtered, mapped)))
}

/// `plan` without the rows whose `key` (an expression over its schema) is
/// none of `keys`' (a plan of one column): a semi join, pushed down through
/// projections, aliases, unions and inner joins to the relation whose
/// columns `key` reads, so that the joins above keep their shape.
fn semi(plan: &LogicalPlan, key: &Expr, keys: &LogicalPlan) -> Result<LogicalPlan> {
    let rebuild = |inputs: Vec<LogicalPlan>| plan.with_new_exprs(plan.expressions(), inputs);
    match plan {
        LogicalPlan::Projection(p) => {
            let inner = through(key, p.schema.as_ref(), |i| p.expr[i].clone().unalias())?;
            rebuild(vec![semi(&p.input, &inner, keys)?])
        }
        LogicalPlan::SubqueryAlias(s) => {
            let inner = by_position(
                std::slice::from_ref(key),
                s.schema.as_ref(),
                s.input.schema(),
            )?;
            rebuild(vec![semi(&s.input, &inner[0], keys)?])
        }
        LogicalPlan::Union(u) => {
            let inputs = u
                .inputs
                .iter()
                .map(|input| {
                    let inner =
                        by_position(std::slice::from_ref(key), u.schema.as_ref(), input.schema())?;
                    semi(input, &inner[0], keys)
                })
                .collect::<Result<Vec<_>>>()?;
            rebuild(inputs)
        }
        LogicalPlan::Join(j) if j.join_type == JoinType::Inner => {
            let columns = key.column_refs();
            if columns.iter().all(|c| j.left.schema().has_column(c)) {
                rebuild(vec![semi(&j.left, key, keys)?, j.right.as_ref().clone()])
            } else if columns.iter().all(|c| j.right.schema().has_column(c)) {
                rebuild(vec![j.left.as_ref().clone(), semi(&j.right, key, keys)?])
            } else {
                semi_here(plan, key, keys)
            }
        }
        _ => semi_here(plan, key, keys),
    }
}

/// [`semi`] at `plan` itself.
fn semi_here(plan: &LogicalPlan, key: &Expr, keys: &LogicalPlan) -> Result<LogicalPlan> {
    let (qualifier, field) = keys.schema().qualified_field(0);
    let keys_key = Expr::Column(Column::new(qualifier.cloned(), field.name()));
    LogicalPlanBuilder::from(plan.clone())
        .join_with_expr_keys(
            keys.clone(),
            JoinType::LeftSemi,
            (vec![key.clone()], vec![keys_key]),
            None,
        )?
        .build()
}

/// A `UNION ALL`, branch by branch.
fn counted_union(union: &Union, keys: &[Expr], names: &Names) -> Result<Counted> {
    let schema = union.schema.as_ref();
    let shared: Vec<String> = keys.iter().map(|_| names.key()).collect();
    let mut branches = Vec::with_capacity(union.inputs.len());
    for input in &union.inputs {
        let mapped = by_position(keys, schema, input.schema())?;
        branches.push(counted(input, &mapped, names)?);
    }
    let count = branches
        .iter()
        .any(|b| b.count.is_some())
        .then(|| names.count());
    let mut all: Option<LogicalPlanBuilder> = None;
    for b in branches {
        // Every branch's columns under the same names, in the same order.
        let mut exprs: Vec<Expr> = b
            .keys
            .iter()
            .zip(&shared)
            .map(|(k, n)| col(k.as_str()).alias(n))
            .collect();
        if let Some(c) = &count {
            exprs.push(b.weight().alias(c));
        }
        let plan = LogicalPlanBuilder::from(b.plan).project(exprs)?.build()?;
        all = Some(match all {
            None => LogicalPlanBuilder::from(plan),
            Some(all) => all.union(plan)?,
        });
    }
    let plan = all.expect("a union has inputs").build()?;
    Ok(Counted {
        plan,
        keys: shared,
        count,
    })
}

/// `SELECT keys, weight FROM plan GROUP BY keys`, `weight` an aggregate, as
/// a [`Counted`].
fn regroup(plan: LogicalPlan, keys: &[Expr], weight: Expr, names: &Names) -> Result<Counted> {
    let (unique, at) = dedup(keys);
    let key_names: Vec<String> = unique.iter().map(|_| names.key()).collect();
    let count_name = names.count();
    let group: Vec<Expr> = unique
        .into_iter()
        .zip(&key_names)
        .map(|(k, n)| k.alias(n))
        .collect();
    let plan = LogicalPlanBuilder::from(plan)
        .aggregate(group, vec![weight.alias(&count_name)])?
        .build()?;
    Ok(Counted {
        plan,
        keys: at.into_iter().map(|i| key_names[i].clone()).collect(),
        count: Some(count_name),
    })
}

/// The distinct expressions of `keys`, and where each key is among them.
fn dedup(keys: &[Expr]) -> (Vec<Expr>, Vec<usize>) {
    let mut unique: Vec<Expr> = Vec::new();
    let at = keys
        .iter()
        .map(|k| match unique.iter().position(|u| u == k) {
            Some(i) => i,
            None => {
                unique.push(k.clone());
                unique.len() - 1
            }
        })
        .collect();
    (unique, at)
}

/// `key`, an expression over `schema`, with each column replaced by
/// `column(i)`, where `i` is the column's position in `schema`.
pub(super) fn through(
    key: &Expr,
    schema: &DFSchema,
    column: impl Fn(usize) -> Expr,
) -> Result<Expr> {
    key.clone()
        .transform(|e| match e {
            Expr::Column(c) => {
                let i = schema.index_of_column(&c)?;
                Ok(Transformed::yes(column(i)))
            }
            e => Ok(Transformed::no(e)),
        })
        .map(|t| t.data)
}

/// `keys` over `from` as the same columns, by position, of `to`.
pub(super) fn by_position(keys: &[Expr], from: &DFSchema, to: &DFSchema) -> Result<Vec<Expr>> {
    keys.iter()
        .map(|k| {
            through(k, from, |i| {
                let (qualifier, field) = to.qualified_field(i);
                Expr::Column(Column::new(qualifier.cloned(), field.name()))
            })
        })
        .collect()
}
