//! One call per value of an edge column (URSA-169):
//! `pagerank(routes, weight => passengers, partition => ym)`.
//!
//! Every catalog function and `algorithms()` take `partition =>`, an
//! expression over the graph's edge table. The call runs once per distinct
//! non-NULL value, over only the edge rows with that value and the nodes at
//! their ends (as `describe(nodes => 'touched')` counts them: a vertex
//! table's nodes on no such edge are not in that run), and its result gets
//! the value as a leading column, named after the column (`ym`) or
//! `partition` for any other expression. Runs come in the values' order;
//! an edge row whose value is NULL is in no run.
//!
//! "Monthly PageRank" needed a view, a vertex view and a property graph per
//! month before (the airlines study's `c.sql` defines 15 of each).
//!
//! It is planned as a lateral call ([`super::apply`]): the distinct values
//! are the left side, and the call, over the edge table filtered to one
//! value, the template. So each value's run is the call as it would be over
//! a graph of those rows, and every argument (weights, `exclude =>`, node
//! values) works as it does there. Each value's graph gets an index of its
//! own, cached (and, in a database, stored) as any graph's is. The edge table
//! is read once for all the values where it can be
//! ([`super::partition_split`], URSA-231).

use std::sync::Arc;

use datafusion::arrow::datatypes::{DataType, Field};
use datafusion::common::tree_node::{TreeNode, TreeNodeRecursion};
use datafusion::common::{Column, DFSchema};
use datafusion::error::Result;
use datafusion::logical_expr::planner::RelationPlannerContext;
use datafusion::logical_expr::{
    col, Expr, ExprSchemable, Extension, JoinType, LogicalPlan, LogicalPlanBuilder, Volatility,
};
use datafusion::sql::sqlparser::ast::{self, FunctionArg, FunctionArgExpr, FunctionArgOperator};
use ursa_core::catalog::{ParamType, Range, Value};

use super::apply::GraphApplyNode;
use super::exclude::{EXCLUDE, EXCLUDE_EDGES};
use super::functions::{self, plan, ALGORITHMS};
use super::traversal::{self, TraversalParam, TraversalParamType};

/// `partition =>`: the edge column a call runs once per value of.
pub const PARTITION: TraversalParam = TraversalParam {
    name: "partition",
    ty: TraversalParamType::Param(ParamType::Weight),
    default: Some(Value::Null),
    range: Range::ANY,
    doc: "An expression over the edge table, such as a month column: the call runs once per \
          distinct non-NULL value, over only that value's edges and the nodes at their ends, \
          and each row starts with the value. NULL runs once over the whole graph.",
};

/// The parameters every graph function takes besides its own; a traversal
/// takes only the first two ([`super::exclude::EXCLUSIONS`]).
pub const CALL_PARAMS: &[&TraversalParam] = &[&EXCLUDE, &EXCLUDE_EDGES, &PARTITION];

/// The qualifier of the distinct values, which the call refers to.
pub(super) const VALUES: &str = "__ursa_partition";

/// The column name for a partition expression that is not a column.
const UNNAMED: &str = "partition";

/// A call's `partition =>` argument among `args`, and the other arguments;
/// `None` when not given or NULL. In `algorithms()`, `partition => degree()`
/// names the column of a call, so a graph function's is left to it.
pub fn take(
    function: &str,
    args: Vec<FunctionArg>,
    context: &dyn RelationPlannerContext,
) -> Result<(Option<ast::Expr>, Vec<FunctionArg>)> {
    let mut found: Option<ast::Expr> = None;
    let mut rest = Vec::with_capacity(args.len());
    for arg in args {
        if let FunctionArg::Named {
            name,
            arg: value,
            operator: FunctionArgOperator::RightArrow,
        } = &arg
        {
            let names_a_call = || {
                function == ALGORITHMS
                    && matches!(value, FunctionArgExpr::Expr(e) if graph_call(e, context).is_some())
            };
            if context.normalize_ident(name.clone()) == PARTITION.name && !names_a_call() {
                let FunctionArgExpr::Expr(expr) = value else {
                    return Err(plan(format!(
                        "{function}(partition =>) must be an expression over the edge table's \
                         columns; got {value}"
                    )));
                };
                if found.replace(expr.clone()).is_some() {
                    return Err(plan(format!(
                        "{function}() was given 'partition' more than once"
                    )));
                }
                continue;
            }
        }
        rest.push(arg);
    }
    let found = found.filter(|e| !matches!(e, ast::Expr::Value(v) if v.value == ast::Value::Null));
    Ok((found, rest))
}

/// The graph function `expr` is a call to, if it is one.
fn graph_call(expr: &ast::Expr, context: &dyn RelationPlannerContext) -> Option<String> {
    let ast::Expr::Function(f) = expr else {
        return None;
    };
    let [part] = f.name.0.as_slice() else {
        return None;
    };
    let name = context.normalize_ident(part.as_ident()?.clone());
    let known = functions::lookup(&name).is_some()
        || functions::duckpgq(&name).is_some()
        || traversal::lookup(&name).is_some();
    known.then_some(name)
}

/// Why `expr` has no value of its own for each edge, if it has none.
fn not_of_an_edge(expr: &Expr) -> Result<Option<&'static str>> {
    let mut why = None;
    expr.apply(|e| {
        why = match e {
            Expr::AggregateFunction(_) => {
                Some("an aggregate, which is one value of many edges; compute it in a view")
            }
            Expr::WindowFunction(_) => {
                Some("a window function, which reads other edges; compute it in a view")
            }
            Expr::ScalarSubquery(_)
            | Expr::Exists(_)
            | Expr::InSubquery(_)
            | Expr::SetComparison(_) => Some("a subquery; join the two in a view"),
            Expr::Unnest(_) => {
                Some("unnest(), which is several values of one edge; unnest it in a view")
            }
            Expr::ScalarFunction(f) if f.func.signature().volatility == Volatility::Volatile => {
                Some(
                    "a function whose value changes each time it is read, such as random(); \
                     store its values in a table",
                )
            }
            _ => None,
        };
        Ok(match why {
            Some(_) => TreeNodeRecursion::Stop,
            None => TreeNodeRecursion::Continue,
        })
    })?;
    Ok(why)
}

/// A planned `partition =>`: the expression over the edge table, and the
/// name of its column in the result.
pub struct Partition {
    expr: Expr,
    data_type: DataType,
    name: String,
    /// The expression as written, for `EXPLAIN`.
    written: String,
    /// The edge table, as the call reads it.
    edges: LogicalPlan,
}

impl Partition {
    /// `written`, planned over the edge table `edges` of a call to
    /// `function`.
    pub fn new(
        function: &str,
        written: ast::Expr,
        edges: &LogicalPlan,
        context: &mut dyn RelationPlannerContext,
    ) -> Result<Self> {
        let text = written.to_string();
        let in_context = |e: datafusion::error::DataFusionError| {
            plan(format!(
                "{function}(partition => {text}): {}",
                crate::user_message(&e).replace('\n', " ")
            ))
        };
        let must = "must be a value of each edge, computed from its columns";
        if let Some(name) = graph_call(&written, context) {
            return Err(plan(format!(
                "{function}(partition => {text}) {must}; {name}() is a graph function, which \
                 returns rows"
            )));
        }
        let expr = context
            .sql_to_expr(written, edges.schema())
            .map_err(in_context)?;
        if let Some(why) = not_of_an_edge(&expr)? {
            return Err(plan(format!(
                "{function}(partition => {text}) {must}; it has {why}"
            )));
        }
        let data_type = expr.get_type(edges.schema()).map_err(in_context)?;
        if expr.column_refs().is_empty() {
            return Err(plan(format!(
                "{function}(partition => {text}) must read the edge table, as partition => \
                 <edge column>: the call runs once per value"
            )));
        }
        let name = match &expr {
            Expr::Column(c) => c.name.clone(),
            _ => UNNAMED.to_string(),
        };
        Ok(Self {
            expr,
            data_type,
            name,
            written: text,
            edges: edges.clone(),
        })
    }

    /// The edge table with only the rows of the value the call runs for:
    /// the call's own edges.
    pub fn edges(&self) -> Result<LogicalPlan> {
        let field = Arc::new(Field::new(&self.name, self.data_type.clone(), true));
        let value = Expr::OuterReferenceColumn(field, self.outer());
        LogicalPlanBuilder::from(self.edges.clone())
            .filter(self.expr.clone().eq(value))?
            .build()
    }

    fn outer(&self) -> Column {
        Column::new(Some(VALUES), &self.name)
    }

    /// The call `template`, planned over [`Self::edges`], run once per value
    /// of `function`'s partition, each value its result's first column.
    pub fn plan(&self, function: &str, template: LogicalPlan) -> Result<LogicalPlan> {
        // An argument that reads a table before the call (`LATERAL
        // pagerank(g, exclude => h.id, partition => m)`) is a reference
        // the runs would not see.
        let mut lateral = false;
        template.apply_with_subqueries(|node| {
            node.apply_expressions(|e| {
                e.apply(|e| {
                    if let Expr::OuterReferenceColumn(_, c) = e {
                        if c.relation.as_ref().is_none_or(|r| r.table() != VALUES) {
                            lateral = true;
                            return Ok(TreeNodeRecursion::Stop);
                        }
                    }
                    Ok(TreeNodeRecursion::Continue)
                })
            })
        })?;
        if lateral {
            return Err(plan(format!(
                "{function}(partition =>) cannot be a LATERAL call yet, with an argument that \
                 reads a table before it; run it once per value without LATERAL, or filter \
                 the edges in a view"
            )));
        }
        if template
            .schema()
            .fields()
            .iter()
            .any(|f| f.name() == &self.name)
        {
            return Err(plan(format!(
                "{function}(partition =>): its column '{}' would have the name of one of the \
                 call's own columns; partition by an expression, such as partition => {} || '', \
                 whose column is named '{UNNAMED}'",
                self.name, self.name
            )));
        }
        let values = LogicalPlanBuilder::from(self.edges.clone())
            .project(vec![self.expr.clone().alias(&self.name)])?
            .filter(col(&self.name).is_not_null())?
            .distinct()?
            .alias(VALUES)?
            .build()?;
        let schema = values.schema().join(template.schema())?;
        let schema: Arc<DFSchema> = Arc::new(schema);
        let apply = GraphApplyNode {
            input: Arc::new(values),
            template: Arc::new(template),
            outer: vec![self.outer()],
            join_type: JoinType::Inner,
            filter: None,
            schema,
            partition: Some(self.written.clone()),
        };
        Ok(LogicalPlan::Extension(Extension {
            node: Arc::new(apply),
        }))
    }
}
