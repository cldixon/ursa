//! Graph functions in `FROM`: `pagerank(g, direction => 'both')`,
//! `density(g)`, `algorithms(g, degree(), community => louvain(seed => 1))`,
//! and the traversals, `hop(g, seeds => [0], steps => 2)`.
//!
//! [`GraphFunctions`] is a DataFusion `RelationPlanner`. It sees the call's
//! syntax, so the first argument can be a bare graph name, the others named
//! literals, `weight =>` an expression over the edge table's columns, the
//! arguments of `algorithms()` nested calls, and a traversal's node ids a
//! list, a subquery or one id. It plans an algorithm or statistic as a
//! [`GraphAlgorithmNode`] over the graph's edge table, and a traversal as a
//! [`GraphTraversalNode`] over the same edge table plus one child plan per
//! node-id argument.
//!
//! A generator, `erdos_renyi(n => 1000, p => 0.01)`, is planned here too, for
//! its named arguments. It takes no graph: it is a scan of a table of its own
//! ([`super::generator`]).
//!
//! ## Node values as a child plan
//!
//! `neighbors_agg` reads one value per node, given as `values => (SELECT id,
//! value FROM ...)`, a query of two columns, or as `attribute => <expr>`, an
//! expression over the graph's node table, planned as `SELECT id, <expr> FROM
//! <graph>.nodes`. Either becomes the node's last child (see
//! [`GraphAlgorithmNode`]), planned as a derived table and run when the node
//! runs, as a traversal's node ids are. Its column types are checked here: the
//! ids integers or strings, the values numbers, or strings, dates or times for
//! `count`, `n_unique`, `min` and `max`. The labels of `label_propagation`
//! (`labels =>`) and `louvain` (`initial =>`) are such a query too.
//!
//! ## Node ids as child plans
//!
//! A traversal's node ids are not values the planner reads: each node-id
//! argument becomes a plan of one column under the traversal node, run when
//! the node runs. A list literal, `[0, 33]`, is a `VALUES` plan (an empty list
//! an empty relation); a single id, `0`, is a one-row `VALUES`; a subquery,
//! `(SELECT id FROM karate.nodes WHERE club = 'Officer')`, is planned as a
//! derived table, so it is optimized with the rest of the query and reads its
//! files only when the query runs.
//!
//! The values must be integers or strings, and cast to the graph's id type: on
//! a graph with integer ids a string must parse exactly as an integer, and
//! floats (even `2.0`), booleans and dates are refused, though Arrow would
//! cast them (#271). A list's values and a single id are checked and cast
//! here, one value at a time (so `[0, 'a']` is not coerced to one type
//! first), and a subquery's column type is checked here; a subquery's values
//! are cast when the node runs. Either way a value that is refused is named in
//! the message: `hop(seeds =>) must be node ids of graph 'karate', which are
//! integers; got 'a'`.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;

use datafusion::arrow::array::{ArrayRef, Int64Array, RecordBatch, StringArray};
use datafusion::arrow::compute::can_cast_types;
use datafusion::arrow::datatypes::{DataType, Field, Fields, Schema};
use datafusion::catalog::default_table_source::{provider_as_source, source_as_provider};
use datafusion::catalog::view::ViewTable;
use datafusion::catalog::CatalogProviderList;
use datafusion::common::tree_node::{Transformed, TransformedResult, TreeNode, TreeNodeRecursion};
use datafusion::common::SchemaError;
use datafusion::common::{Column, DFSchema, ScalarValue, TableReference};
use datafusion::datasource::listing::ListingTable;
use datafusion::datasource::MemTable;
use datafusion::error::{DataFusionError, Result};
use datafusion::logical_expr::expr_fn::cast;
use datafusion::logical_expr::planner::{
    PlannedRelation, RelationPlanner, RelationPlannerContext, RelationPlanning,
};
use datafusion::logical_expr::simplify::SimplifyContext;
use datafusion::logical_expr::TableSource;
use datafusion::logical_expr::{
    EmptyRelation, Expr, ExprSchemable, Extension, Literal as _, LogicalPlan, LogicalPlanBuilder,
    Volatility,
};
use datafusion::optimizer::simplify_expressions::ExprSimplifier;
use datafusion::sql::sqlparser::ast::{
    self, visit_expressions_mut, FunctionArg, FunctionArgExpr, FunctionArgOperator,
    FunctionArguments, TableFactor, TableFunctionArgs, UnaryOperator, Value, Visit, VisitMut,
};
use datafusion::sql::sqlparser::parser::Parser;
use datafusion::sql::sqlparser::tokenizer::Token;
use futures::FutureExt;
use ursa_core::algo::AggKind;
use ursa_core::catalog::{Call, FunctionSpec, ParamType};

use super::exclude::{EDGES_QUERY, EXCLUDE, EXCLUDE_EDGES, EXCLUSIONS};
use super::functions::{
    self, did_you_mean, is_per_node, nested_signature, plan, signature, DuckPgqName, Given,
    Literal, ALGORITHMS, VALUES_QUERY,
};
use super::generator::{self, Argument};
use super::kernels;
use super::node::{
    endpoint_id_type, time_column, weight_column, Excluded, GraphAlgorithmNode, GraphTraversalNode,
    Output, WEIGHTED_DESTINATION, WEIGHTED_SOURCE,
};
use super::partition::{self, Partition};
use super::path_search::{EdgeFilter, PathColumns, PathSearchNode, Search};
use super::provenance;
use super::schema_metadata::SchemaMetadataNode;
use super::sides::{self, Sides, TwoTables};
use super::times;
use super::traversal::{
    self, Traversal, TraversalParam, TraversalParamType, TraversalSpec, LABELS_QUERY, PAIRS_QUERY,
};
use super::{GraphDef, GraphRegistry, PropertyGraph, VertexTable};

/// Plans graph function calls in `FROM`.
#[derive(Debug)]
pub struct GraphFunctions {
    registry: Arc<GraphRegistry>,
    /// The session's catalogs, where edge tables are looked up.
    catalogs: Arc<dyn CatalogProviderList>,
}

impl GraphFunctions {
    pub fn new(registry: Arc<GraphRegistry>, catalogs: Arc<dyn CatalogProviderList>) -> Self {
        Self { registry, catalogs }
    }
}

/// Which table function a call is.
#[derive(Clone, Copy)]
enum Target {
    /// A catalog function.
    Function(&'static FunctionSpec),
    /// `algorithms(g, ...)`.
    Algorithms,
    /// A traversal.
    Traversal(&'static TraversalSpec),
    /// DuckPGQ's name for a catalog function (#298).
    DuckPgq(&'static DuckPgqName),
    /// A generator, which takes no graph (URSA-194).
    Generator(&'static TraversalSpec),
}

impl Target {
    fn name(&self) -> &'static str {
        match self {
            Target::Function(spec) => spec.name,
            Target::Algorithms => ALGORITHMS,
            Target::Traversal(spec) | Target::Generator(spec) => spec.name,
            Target::DuckPgq(d) => d.name,
        }
    }

    /// The call with every parameter at its default, for messages.
    fn signature(&self) -> String {
        match self {
            Target::Function(spec) => signature(spec),
            Target::Algorithms => ALGORITHMS_SIGNATURE.to_string(),
            Target::Traversal(spec) | Target::Generator(spec) => spec.signature(),
            Target::DuckPgq(d) => format!("{}(<graph>, <vertex table>, <edge table>)", d.name),
        }
    }
}

const ALGORITHMS_SIGNATURE: &str =
    "algorithms(<graph>, degree(direction => 'both'), community => louvain(seed => 1), ...)";

thread_local! {
    /// Whether the relation being planned is inside a `GRAPH_TABLE`'s
    /// pattern: DataFusion plans a statement on one thread, start to end.
    static IN_PATTERN: Cell<bool> = const { Cell::new(false) };
}

/// Sets [`IN_PATTERN`] until it is dropped.
struct InPattern(bool);

impl InPattern {
    fn set(inside: bool) -> Self {
        Self(IN_PATTERN.replace(inside))
    }
}

impl Drop for InPattern {
    fn drop(&mut self) {
        IN_PATTERN.set(self.0);
    }
}

impl RelationPlanner for GraphFunctions {
    fn plan_relation(
        &self,
        relation: TableFactor,
        context: &mut dyn RelationPlannerContext,
    ) -> Result<RelationPlanning> {
        // A table a subquery inside a pattern reads (URSA-34).
        if IN_PATTERN.get() && matches!(&relation, TableFactor::Table { args: None, .. }) {
            return self.plan_pattern_table(relation, context);
        }
        // `LATERAL connected_components(g, exclude => h.id)`: a graph
        // function whose arguments may read the tables before it (URSA-131),
        // or `LATERAL GRAPH_TABLE (…)`, whose pattern may (URSA-34).
        // Planned as the call it is, its outer columns left as references;
        // the join that holds it becomes a `GraphApply` (see `super::apply`).
        if let TableFactor::Function {
            lateral: true,
            name,
            args,
            with_ordinality: false,
            alias,
        } = &relation
        {
            let is_graph_function = match name.0.as_slice() {
                [part] => part.as_ident().is_some_and(|i| {
                    let f = context.normalize_ident(i.clone());
                    f == ALGORITHMS
                        || f == super::pattern::FUNCTION
                        || functions::lookup(&f).is_some()
                        || traversal::lookup(&f).is_some()
                        || generator::lookup(&f).is_some()
                        || functions::duckpgq(&f).is_some()
                }),
                _ => false,
            };
            if is_graph_function {
                let table = TableFactor::Table {
                    name: name.clone(),
                    alias: alias.clone(),
                    args: Some(ast::TableFunctionArgs {
                        args: args.clone(),
                        settings: None,
                    }),
                    with_hints: Vec::new(),
                    version: None,
                    with_ordinality: false,
                    partitions: Vec::new(),
                    json_path: None,
                    sample: None,
                    index_hints: Vec::new(),
                };
                return self.plan_relation(table, context);
            }
        }
        let TableFactor::Table {
            name,
            args: Some(args),
            ..
        } = &relation
        else {
            return Ok(RelationPlanning::Original(Box::new(relation)));
        };
        let [part] = name.0.as_slice() else {
            return Ok(RelationPlanning::Original(Box::new(relation)));
        };
        let Some(ident) = part.as_ident() else {
            return Ok(RelationPlanning::Original(Box::new(relation)));
        };
        let function_name = context.normalize_ident(ident.clone());
        if function_name == super::pattern::FUNCTION {
            return self.plan_graph_table(relation, context);
        }
        let target = if function_name == ALGORITHMS {
            Target::Algorithms
        } else if let Some(spec) = functions::lookup(&function_name) {
            Target::Function(spec)
        } else if let Some(spec) = traversal::lookup(&function_name) {
            Target::Traversal(spec)
        } else if let Some(d) = functions::duckpgq(&function_name) {
            Target::DuckPgq(d)
        } else if let Some(spec) = generator::lookup(&function_name) {
            Target::Generator(spec)
        } else {
            if let Some(why) = functions::duckpgq_path_function(&function_name)
                .or_else(|| functions::duckpgq_refused(&function_name))
            {
                return Err(plan(why));
            }
            // Not ours, unless its first argument names a graph: then it is a
            // misspelled graph function.
            if self.first_argument_is_a_graph(args, context) {
                return Err(no_such_function(
                    &function_name,
                    "",
                    functions::names_over_a_graph().collect(),
                ));
            }
            return Ok(RelationPlanning::Original(Box::new(relation)));
        };
        let TableFactor::Table {
            args: Some(args),
            alias,
            with_hints,
            version,
            with_ordinality,
            partitions,
            json_path,
            sample,
            index_hints,
            ..
        } = relation
        else {
            unreachable!("matched above")
        };
        if !with_hints.is_empty()
            || version.is_some()
            || with_ordinality
            || !partitions.is_empty()
            || json_path.is_some()
            || sample.is_some()
            || !index_hints.is_empty()
            || args.settings.is_some()
        {
            return Err(plan(format!(
                "{}() takes no table modifiers; write {}",
                target.name(),
                target.signature()
            )));
        }
        if let Target::Generator(spec) = target {
            return planned(generator_scan(spec, args.args, context)?, target, alias);
        }
        let (graph, two, rest) = self.graph_argument(target, args, context)?;
        // `exclude =>` and `exclude_edges =>` (URSA-131), on every function.
        let (exclusions, rest) = Exclusions::take(target, rest, context)?;
        // Node ids that are keys of several columns (URSA-143): the result's
        // ids are given as structs; node ids are not taken as arguments yet.
        let key = self.id_key(&graph, two.as_ref(), context)?;
        if key.is_some() && two.is_some() {
            return Err(DataFusionError::NotImplemented(format!(
                "{}() over an edge table between two vertex tables, one of whose keys has \
                 several columns, is not supported yet: the ids of both tables are one column. \
                 Give the nodes a key of one column in a view to use it",
                target.name()
            )));
        }
        let key_columns: Option<Vec<String>> = key
            .as_ref()
            .map(|fields| fields.iter().map(|f| f.name().clone()).collect());
        let key_columns = key_columns.as_deref();
        let planned = |plan: LogicalPlan, target: Target, alias: Option<ast::TableAlias>| {
            planned(decoded(plan, key.as_ref(), target)?, target, alias)
        };
        // `partition =>` (URSA-169), on every function but the traversals.
        let (partition, rest) = partition::take(target.name(), rest, context)?;
        if let (Some(_), Target::Traversal(spec)) = (&partition, target) {
            return Err(plan(format!(
                "{}() takes no 'partition': partition => runs the algorithms and statistics \
                 once per value; filter the edge table in a view for a traversal",
                spec.name
            )));
        }
        let edges = self.edge_table(&graph, context)?;
        let partition = partition
            .map(|p| Partition::new(target.name(), p, &edges, context))
            .transpose()?;
        // Each value's run reads that value's edges, and its nodes are the
        // ones at their ends, not the vertex table's.
        let (edges, vertices) = match &partition {
            Some(p) => (p.edges()?, None),
            None => (edges, self.vertex_keys(&graph, context)?),
        };
        // An edge table between two vertex tables: the nodes are the rows of
        // both (URSA-243).
        let (edges, vertices, two) = match two {
            None => (edges, vertices, None),
            Some(tables) => {
                let (edges, keys, sides) = self.two_sides(&tables, edges, context)?;
                (edges, Some(keys), Some((tables, sides)))
            }
        };
        let partitioned = |plan: LogicalPlan| match &partition {
            Some(p) => p.plan(target.name(), plan),
            None => Ok(plan),
        };
        let mut weights = WeightSet::new(edges.schema().as_ref().clone());
        let (outputs, per_node) = match target {
            // A neighbour aggregation's node values, or articulation_points'
            // optional ones (URSA-163).
            Target::Function(spec)
                if spec.reads_attribute()
                    || (functions::takes_node_weights(spec)
                        && gives_values(spec, &rest, context)) =>
            {
                let nodes = |c: &dyn RelationPlannerContext| {
                    self.table_source(&TableReference::partial(graph.name.as_str(), "nodes"), c)
                };
                let node = values_node(spec, &graph, edges, vertices, rest, context, &nodes)?;
                let node = exclusions.apply(node, target.name(), key_columns, context)?;
                let plan = LogicalPlan::Extension(Extension {
                    node: Arc::new(node),
                });
                return planned(partitioned(plan)?, target, alias);
            }
            Target::Function(spec) => {
                // Node values given as NULL are none.
                let rest = match functions::takes_node_weights(spec) {
                    true => without_values(spec, rest, context),
                    false => rest,
                };
                let (call, weight, assumed_direction) =
                    resolve_call(spec, rest, context, &mut weights, "")?;
                if let Call::Assortativity { kind, .. } = call {
                    if kind != "auto" {
                        return Err(plan(format!(
                            "{f}(kind => '{kind}') says what the node values are, and there are \
                             none: give values => {VALUES_QUERY} or attribute => <expr>. Without \
                             them {f}() compares degrees",
                            f = spec.name
                        )));
                    }
                }
                let outputs = functions::outputs(spec)
                    .iter()
                    .enumerate()
                    // No node values, no column of theirs.
                    .filter(|(_, o)| !functions::needs_node_weights(o))
                    .map(|(field, o)| Output {
                        name: o.name.to_string(),
                        call,
                        field,
                        weight,
                        assumed_direction,
                    })
                    .collect();
                (outputs, is_per_node(spec))
            }
            Target::DuckPgq(d) => {
                let spec = d.spec();
                let rest = duckpgq_args(d, rest, context)?;
                // DuckPGQ's edges are directed: its calls take 'out' as
                // written, with no notice.
                let (call, weight, _) = resolve_call(spec, rest, context, &mut weights, "")
                    .map_err(|e| match e {
                        DataFusionError::Plan(m) => plan(format!(
                            "{}() is DuckPGQ's name for {}: {m}",
                            d.name,
                            d.ursa_call()
                        )),
                        other => other,
                    })?;
                let outputs = vec![Output {
                    name: d.column.to_string(),
                    call,
                    field: 0,
                    weight,
                    assumed_direction: false,
                }];
                (outputs, is_per_node(spec))
            }
            Target::Generator(_) => unreachable!("planned above, without a graph"),
            Target::Algorithms => (algorithms(rest, context, &mut weights)?, true),
            Target::Traversal(spec) => {
                let nodes = |c: &dyn RelationPlannerContext| {
                    self.table_source(&TableReference::partial(graph.name.as_str(), "nodes"), c)
                };
                let two = two.as_ref();
                let node =
                    traversal_node(spec, &graph, edges, vertices, rest, context, &nodes, two)?;
                let excluded = exclusions.plans(
                    &node.graph,
                    &node.id_type,
                    spec.name,
                    key_columns,
                    context,
                )?;
                let node = match excluded {
                    Some((nodes, edges, excluded)) => {
                        node.with_exclusions(nodes, edges, excluded)?
                    }
                    None => node,
                };
                let plan = LogicalPlan::Extension(Extension {
                    node: Arc::new(node),
                });
                return planned(plan, target, alias);
            }
        };
        let node = node(&graph, edges, vertices, weights, outputs, per_node)?;
        let node = exclusions.apply(node, target.name(), key_columns, context)?;
        let plan = LogicalPlan::Extension(Extension {
            node: Arc::new(node),
        });
        planned(partitioned(plan)?, target, alias)
    }
}

/// `plan`, the result of the graph function `target`, with its node ids
/// given as the key `key` when the graph's keys have several columns (see
/// [`super::composite`]): the columns a traversal says are ids, and any
/// other function's column whose role is `node`.
fn decoded(plan: LogicalPlan, key: Option<&Fields>, target: Target) -> Result<LogicalPlan> {
    let Some(key) = key else {
        return Ok(plan);
    };
    let schema = Arc::clone(plan.schema());
    let is_id = |f: &Field| match target {
        Target::Traversal(spec) => spec
            .outputs
            .iter()
            .any(|o| o.ty == traversal::OutputType::Id && o.name == f.name()),
        _ => f.metadata().get(provenance::ROLE).map(String::as_str) == Some(provenance::ROLE_NODE),
    };
    if !schema.fields().iter().any(|f| is_id(f)) {
        return Ok(plan);
    }
    let exprs: Vec<Expr> = schema
        .iter()
        .map(|(q, f)| {
            let column = Expr::Column(Column::new(q.cloned(), f.name()));
            match is_id(f) {
                true => provenance::marked(
                    super::composite::decode(column, key.clone())
                        .alias_qualified(q.cloned(), f.name()),
                    f.metadata().clone().into_iter().collect(),
                ),
                false => column,
            }
        })
        .collect();
    LogicalPlanBuilder::from(plan).project(exprs)?.build()
}

/// The planned relation for the graph node `plan`.
fn planned(
    plan: LogicalPlan,
    target: Target,
    alias: Option<ast::TableAlias>,
) -> Result<RelationPlanning> {
    // Unaliased, the columns are qualified by the function's name, as a
    // table's are by the table's, so `JOIN degree(g) USING (id)` can be
    // followed by another join on `id`.
    let plan = match alias {
        Some(_) => plan,
        None => LogicalPlanBuilder::from(plan)
            .alias(target.name())?
            .build()?,
    };
    Ok(RelationPlanning::Planned(Box::new(PlannedRelation::new(
        plan, alias,
    ))))
}

/// Looks up a graph's node table, `<graph>.nodes`, as a table source.
type NodeTable<'a> = dyn Fn(&dyn RelationPlannerContext) -> Result<Arc<dyn TableSource>> + 'a;

/// The node for a call to `spec`, a function that reads node values
/// (`neighbors_agg`) or labels (`label_propagation`), over the edge table `edges` of `graph`, with the
/// arguments after the graph (see the module docs).
#[allow(clippy::too_many_arguments)]
fn values_node(
    spec: &'static FunctionSpec,
    graph: &GraphDef,
    edges: LogicalPlan,
    vertices: Option<LogicalPlan>,
    args: Vec<FunctionArg>,
    context: &mut dyn RelationPlannerContext,
    nodes: &NodeTable,
) -> Result<GraphAlgorithmNode> {
    let f = spec.name;
    // The query's parameter: `values`, or the labels the function takes.
    let labels = functions::node_labels(spec).map(|p| p.name);
    let query_param = labels.unwrap_or("values");
    let query_form = labels.map_or(VALUES_QUERY, |_| LABELS_QUERY);
    let second = labels.map_or("values", |_| "labels");
    // `values =>` and `attribute =>` are plans; the rest are literals.
    let mut values: Option<ast::Expr> = None;
    let mut attribute: Option<ast::Expr> = None;
    let mut literals = Vec::new();
    for arg in args {
        if let FunctionArg::Named {
            name,
            arg: FunctionArgExpr::Expr(expr),
            operator: FunctionArgOperator::RightArrow,
        } = &arg
        {
            let name = context.normalize_ident(name.clone());
            let slot = match name.as_str() {
                n if n == query_param => &mut values,
                "attribute" if labels.is_none() => &mut attribute,
                _ => {
                    literals.push(arg);
                    continue;
                }
            };
            if slot.replace(expr.clone()).is_some() {
                return Err(plan(format!("{f}() was given '{name}' more than once")));
            }
            continue;
        }
        literals.push(arg);
    }
    let mut weights = WeightSet::new(edges.schema().as_ref().clone());
    let (mut call, weight, assumed_direction) =
        resolve_call(spec, literals, context, &mut weights, "")?;
    if let Call::LabelPropagation {
        synchronous: true, ..
    } = call
    {
        return Err(plan(format!(
            "{f}(synchronous => true) starts every node from a label of its own, so it takes no \
             '{query_param}'; leave one of the two out"
        )));
    }
    // Node weights, as articulation_points takes them: numbers only.
    let weighs = !spec.reads_attribute() && labels.is_none();
    // Strings, dates and times are compared, not added.
    let by_order = matches!(
        call,
        Call::NeighborAgg {
            agg: AggKind::Count | AggKind::NUnique | AggKind::Min | AggKind::Max,
            ..
        }
    );
    let edges = edge_inputs(graph, edges, vertices, weights)?;
    let id_type = endpoint_id_type(&graph.name, &edges.input, &edges.source, &edges.destination)?;
    let in_param = |param: &'static str| {
        move |e: DataFusionError| {
            plan(format!(
                "{f}({param} =>): {}",
                crate::user_message(&e).replace('\n', " ")
            ))
        }
    };
    let (param, values) = match (values, attribute) {
        (Some(_), Some(_)) => return Err(values_and_attribute(f)),
        (None, None) => return Err(no_values(f, &signature(spec))),
        (Some(ast::Expr::Subquery(query)), None) => {
            let values = context
                .plan(TableFactor::Derived {
                    lateral: false,
                    subquery: query,
                    alias: None,
                    sample: None,
                })
                .map_err(in_param(query_param))?;
            (query_param, values)
        }
        (Some(other), None) => {
            return Err(plan(format!(
                "{f}({query_param} =>) must be a query of two columns, node ids then {second}, \
                 as {query_param} => {query_form}; got {other}"
            )))
        }
        (None, Some(expr)) => {
            let values =
                attribute_values(graph, expr, context, nodes)?.map_err(in_param("attribute"))?;
            ("attribute", values)
        }
    };
    // Ids given as the keys of several columns they are (URSA-143).
    let values = match graph.id_columns() {
        Some((_, columns)) => super::composite::ids_as_text(values, 1, columns)?,
        _ => values,
    };
    let schema = values.schema();
    let columns = schema.fields().len();
    if columns != 2 {
        return Err(plan(format!(
            "{f}({param} =>) must be a query of two columns, node ids then {second}; it returns \
             {columns} columns"
        )));
    }
    let (ids, value) = (schema.field(0).data_type(), schema.field(1).data_type());
    if !traversal::is_node_id_type(ids, &id_type) {
        let kind = match id_type {
            DataType::Int64 => "integers",
            _ => "strings",
        };
        return Err(plan(format!(
            "{f}({param} =>): the first column must be node ids of graph '{}', which are \
             {kind}; got a column of type {ids}",
            graph.name
        )));
    }
    // An attribute to compare across edges: numbers or categories, by its
    // type unless the call says which.
    if let Call::Assortativity { kind, .. } = &mut call {
        let ordered = kernels::is_ordered(value);
        let numbers = value == &DataType::Null || can_cast_types(value, &DataType::Float64);
        if !ordered && !numbers {
            return Err(plan(format!(
                "{f}({param} =>): the node values must be numbers or categories (strings, \
                 booleans, dates or times); got a column of type {value}"
            )));
        }
        if *kind == "numeric" && ordered {
            return Err(plan(format!(
                "{f}(kind => 'numeric') needs numbers, and the values are of type {value}; use \
                 kind => 'categorical'"
            )));
        }
        if *kind == "auto" {
            *kind = match value {
                DataType::Null => "numeric",
                t if is_numeric(t) => "numeric",
                DataType::Dictionary(_, t) if is_numeric(t) => "numeric",
                _ => "categorical",
            };
        }
    } else if weighs && !(value == &DataType::Null || can_cast_types(value, &DataType::Float64))
        || weighs && kernels::is_ordered(value)
    {
        return Err(plan(format!(
            "{f}({param} =>): the node {} must be numbers; got a column of type {value}",
            match functions::kernel_takes_node_values(spec) {
                true => "scores",
                false => "weights",
            }
        )));
    } else if labels.is_some() {
        if let Some(want) = kernels::refused_labels(&call, value) {
            return Err(plan(format!(
                "{f}({param} =>): the labels must be {want}; got a column of type {value}"
            )));
        }
    } else if kernels::is_ordered(value) {
        if !by_order {
            let agg = call
                .values()
                .into_iter()
                .find(|(p, _)| p.name == "agg")
                .map(|(_, v)| functions::sql_value(&v))
                .unwrap_or_default();
            let what = if kernels::is_string(value) {
                "strings".to_string()
            } else {
                format!("of type {value}")
            };
            return Err(plan(format!(
                "{f}(agg => {agg}) needs numbers, and the values are {what}; only 'count', \
                 'n_unique', 'min' and 'max' take strings, dates and times"
            )));
        }
    } else if !(value == &DataType::Null || can_cast_types(value, &DataType::Float64)) {
        return Err(plan(format!(
            "{f}({param} =>): the values must be numbers, or strings, dates or times for \
             'count', 'n_unique', 'min' and 'max'; got a column of type {value}"
        )));
    }
    let outputs = functions::outputs(spec)
        .iter()
        .enumerate()
        .map(|(field, o)| Output {
            name: o.name.to_string(),
            call,
            field,
            weight,
            assumed_direction,
        })
        .collect();
    GraphAlgorithmNode::try_new(
        graph.name.clone(),
        Arc::new(edges.input),
        edges.weighted,
        edges.vertices,
        Some(Arc::new(values)),
        edges.source,
        edges.destination,
        edges.weights,
        outputs,
        is_per_node(spec),
        vertex_label(graph),
    )
}

/// The error of a call to `f` given both forms of node values.
fn values_and_attribute(f: &str) -> DataFusionError {
    plan(format!(
        "{f}() takes 'values' or 'attribute', not both: values => {VALUES_QUERY} is a query of \
         node ids and values, attribute => <expr> an expression over the graph's node table"
    ))
}

/// The error of a call to `f` that needs node values and was given none.
fn no_values(f: &str, signature: &str) -> DataFusionError {
    plan(format!(
        "{f}() needs the value of each node: values => {VALUES_QUERY}, a query of node ids and \
         values, or attribute => <expr>, an expression over the graph's node table. Write \
         {signature}"
    ))
}

/// `attribute => <expr>` as the node values it stands for: `SELECT id, <expr>
/// FROM <graph>.nodes`, planned here: the node table is not among the tables
/// the statement names, which are all a subquery could read. The inner error
/// is the expression's.
fn attribute_values(
    graph: &GraphDef,
    expr: ast::Expr,
    context: &mut dyn RelationPlannerContext,
    nodes: &NodeTable,
) -> Result<Result<LogicalPlan>> {
    let table = TableReference::partial(graph.name.as_str(), "nodes");
    let scan = LogicalPlanBuilder::scan(table.clone(), nodes(&*context)?, None)?.build()?;
    Ok(context.sql_to_expr(expr, scan.schema()).and_then(|value| {
        let values = LogicalPlanBuilder::from(scan)
            .project(vec![
                Expr::Column(Column::new(Some(table), "id")),
                value.alias("value"),
            ])?
            .build()?;
        // The nodes table gives a key of several columns as a struct; the
        // index holds its text (see `super::composite`).
        match graph.id_columns() {
            Some((_, columns)) => super::composite::ids_as_text(values, 1, columns),
            None => Ok(values),
        }
    }))
}

/// The node for a call to the traversal `spec` over the edge table `edges` of
/// `graph`, with the arguments after the graph; `nodes` is the graph's node
/// table, for an `attribute =>`.
#[allow(clippy::too_many_arguments)]
fn traversal_node(
    spec: &'static TraversalSpec,
    graph: &GraphDef,
    edges: LogicalPlan,
    vertices: Option<LogicalPlan>,
    args: Vec<FunctionArg>,
    context: &mut dyn RelationPlannerContext,
    node_table: &NodeTable,
    two: Option<&(TwoTables, Sides)>,
) -> Result<GraphTraversalNode> {
    let f = spec.name;
    let mut attribute: Option<ast::Expr> = None;
    let mut weights = WeightSet::new(edges.schema().as_ref().clone());
    let mut expressions: Vec<(&'static str, String)> = Vec::new();
    let mut times: Vec<(&'static TraversalParam, ast::Expr)> = Vec::new();
    let mut literals = Vec::new();
    let node_params: Vec<&TraversalParam> = spec.node_params().collect();
    let mut nodes: Vec<Option<ast::Expr>> = vec![None; node_params.len()];
    let mut seen = HashSet::new();
    for arg in args {
        let FunctionArg::Named {
            name,
            arg,
            operator: FunctionArgOperator::RightArrow,
        } = arg
        else {
            return Err(plan(format!(
                "{f}() takes its parameters by name, as name => value; got {arg}. Write {}",
                spec.signature()
            )));
        };
        let name = context.normalize_ident(name);
        let Some(param) = spec.param(&name) else {
            return Err(traversal::unknown_param(
                spec,
                &name,
                Some(given(&arg)),
                EXCLUSIONS,
            ));
        };
        if !seen.insert(name.clone()) {
            return Err(plan(format!("{f}() was given '{name}' more than once")));
        }
        let FunctionArgExpr::Expr(expr) = arg else {
            return Err(plan(format!(
                "{f}({name} =>) must be a value or an expression; got {arg}"
            )));
        };
        if param.takes_nodes() {
            let i = node_params
                .iter()
                .position(|p| p.name == param.name)
                .expect("a node parameter");
            nodes[i] = Some(expr);
        } else if param.is_attribute() {
            attribute = Some(expr).filter(|e| !is_null(e));
        } else if param.is_weight() {
            let written = expr.to_string();
            if weights.add(f, expr, context)?.is_some() {
                expressions.push((param.name, written));
            }
        } else if param.is_time() {
            if !is_null(&expr) {
                expressions.push((param.name, expr.to_string()));
                times.push((param, expr));
            }
        } else {
            let arg = FunctionArgExpr::Expr(expr);
            let value = literal(&arg).ok_or_else(|| {
                plan(format!(
                    "{f}({name} =>) must be a literal (a number, a string or NULL); got {arg}"
                ))
            })?;
            literals.push((name, value));
        }
    }
    // An optional one not given, or NULL, stays `None`.
    let nodes = node_params
        .iter()
        .zip(nodes)
        .map(|(p, n)| match (n, p.default) {
            (Some(n), Some(_)) if is_null(&n) => Ok(None),
            (None, None) => Err(traversal::missing_param(spec, p)),
            (n, _) => Ok(n),
        })
        .collect::<Result<Vec<_>>>()?;
    // Node values are given one way or the other (`mixing_matrix`).
    if spec.params.iter().any(TraversalParam::is_attribute) {
        let values = node_params
            .iter()
            .zip(&nodes)
            .any(|(p, n)| p.ty == TraversalParamType::Labels && n.is_some());
        match (values, &attribute) {
            (true, Some(_)) => return Err(values_and_attribute(f)),
            (false, None) => return Err(no_values(f, &spec.signature())),
            _ => {}
        }
    }
    let (constants, time_type) = match spec.takes_times() {
        true => edge_times(spec, times, &mut weights, context)?,
        false => (Vec::new(), DataType::Null),
    };
    let edges = edge_inputs(graph, edges, vertices, weights)?;
    let given_nodes: Vec<bool> = nodes.iter().map(Option::is_some).collect();
    traversal::one_chance(spec, &literals, !edges.weights.is_empty())?;
    let mut traversal =
        traversal::resolve(spec, &literals)?.given(&given_nodes, !edges.weights.is_empty())?;
    // `find_cycle`'s optional source: given, or anywhere.
    if let Some((tables, _)) = two {
        let direction = literals.iter().any(|(name, _)| name == "direction");
        tables.on_the_side_named(&mut traversal, direction)?;
    }
    if let Traversal::FindCycle { from_source } = &mut traversal {
        *from_source = given_nodes[0];
    }
    // A constant of the statement is read here, any other when it runs.
    let mut read_later = Vec::new();
    for (name, argument, value) in constants {
        match value {
            Constant::Value(v) => traversal.set_constant(name, &argument, &v, &time_type)?,
            Constant::Query(plan) => read_later.push((name, Arc::new(plan))),
        }
    }
    // The node ids are checked against the graph's id type as they are
    // planned, so the id type comes first.
    let id_type = endpoint_id_type(&graph.name, &edges.input, &edges.source, &edges.destination)?;
    let ids = NodeIds {
        function: spec.name,
        graph: &graph.name,
        id_type: &id_type,
        key: graph.id_columns().map(|(_, columns)| columns),
    };
    let mut inputs = Vec::with_capacity(nodes.len());
    let mut written = Vec::with_capacity(nodes.len());
    let mut from_query = Vec::with_capacity(nodes.len());
    for (p, expr) in node_params.iter().zip(nodes) {
        let attribute = match p.ty {
            TraversalParamType::Labels => attribute.take(),
            _ => None,
        };
        if let Some(attribute) = attribute {
            written.push(format!(
                "(SELECT id, {attribute} FROM {}.nodes)",
                graph.name
            ));
            from_query.push(true);
            let values = attribute_values(graph, attribute, context, node_table)?;
            inputs.push(Arc::new(values.map_err(|e| {
                plan(format!(
                    "{f}(attribute =>): {}",
                    crate::user_message(&e).replace('\n', " ")
                ))
            })?));
            continue;
        }
        let Some(expr) = expr else {
            written.push("NULL".to_string());
            from_query.push(false);
            inputs.push(Arc::new(no_ids(p.columns())?));
            continue;
        };
        written.push(expr.to_string());
        // Ids from a subquery are the data's: one that is not a node is
        // skipped, where a literal one is an error (#416).
        from_query.push(matches!(expr, ast::Expr::Subquery(_)));
        inputs.push(Arc::new(ids.input(p, expr, context)?));
    }
    GraphTraversalNode::try_new(
        graph.name.clone(),
        traversal,
        Arc::new(edges.input),
        edges.weighted,
        edges.vertices,
        expressions,
        inputs,
        written,
        from_query,
        edges.source,
        edges.destination,
        vertex_label(graph),
        graph.edges.name.clone(),
        two.map(|(_, sides)| sides.clone()),
    )
    .map(|node| node.with_constants(read_later))
}

/// The scan for a call to the generator `spec`: its arguments, all literals.
fn generator_scan(
    spec: &'static TraversalSpec,
    args: Vec<FunctionArg>,
    context: &dyn RelationPlannerContext,
) -> Result<LogicalPlan> {
    let f = spec.name;
    let mut arguments: Vec<(String, Argument)> = Vec::new();
    for arg in named_args(args) {
        let FunctionArg::Named {
            name,
            arg,
            operator: FunctionArgOperator::RightArrow,
        } = arg
        else {
            return Err(plan(format!(
                "{f}() takes no graph, and its parameters by name, as name => value; got {arg}. \
                 Write {}",
                spec.signature()
            )));
        };
        let name = context.normalize_ident(name);
        let Some(param) = spec.param(&name) else {
            return Err(traversal::unknown_param(
                spec,
                &name,
                Some(given(&arg)),
                &[],
            ));
        };
        if arguments.iter().any(|(n, _)| *n == name) {
            return Err(plan(format!("{f}() was given '{name}' more than once")));
        }
        let argument = if param.ty == TraversalParamType::Integers {
            Argument::Integers(integers(&arg).ok_or_else(|| {
                plan(format!(
                    "{f}({name} =>) must be a list of non-negative integers below 2^32, such as \
                     [100, 50]; got {arg}"
                ))
            })?)
        } else {
            Argument::Literal(literal(&arg).ok_or_else(|| {
                plan(format!(
                    "{f}({name} =>) must be a literal (a number, a boolean or NULL); got {arg}"
                ))
            })?)
        };
        arguments.push((name, argument));
    }
    let (call, table) = generator::table(spec, &arguments)?;
    LogicalPlanBuilder::scan(
        TableReference::bare(call),
        provider_as_source(Arc::new(table)),
        None,
    )?
    .build()
}

/// The list of integers `arg` is, `[100, 50]`, if it is one.
fn integers(arg: &FunctionArgExpr) -> Option<Vec<u32>> {
    let FunctionArgExpr::Expr(ast::Expr::Array(list)) = arg else {
        return None;
    };
    let integer = |e: &ast::Expr| match literal(&FunctionArgExpr::Expr(e.clone()))? {
        Literal::Number(n) => n.parse().ok(),
        _ => None,
    };
    list.elem.iter().map(integer).collect()
}

/// Whether `expr` is the literal NULL.
fn is_null(expr: &ast::Expr) -> bool {
    matches!(expr, ast::Expr::Value(v) if v.value == Value::Null)
}

/// A plan of no node ids, in `columns` columns.
fn no_ids(columns: usize) -> Result<LogicalPlan> {
    let fields: Vec<Field> = ["id", "other"][..columns]
        .iter()
        .map(|name| Field::new(*name, DataType::Null, true))
        .collect();
    Ok(LogicalPlan::EmptyRelation(EmptyRelation {
        produce_one_row: false,
        schema: Arc::new(DFSchema::try_from(Schema::new(fields))?),
    }))
}

/// A call's `exclude =>` and `exclude_edges =>` arguments, as written
/// (URSA-131; see [`super::exclude`]).
#[derive(Default)]
struct Exclusions {
    nodes: Option<ast::Expr>,
    edges: Option<ast::Expr>,
}

impl Exclusions {
    /// The exclusions among `args`, and the other arguments. Inside
    /// `algorithms()`, `exclude => degree()` names a column, not an
    /// exclusion.
    fn take(
        target: Target,
        args: Vec<FunctionArg>,
        context: &dyn RelationPlannerContext,
    ) -> Result<(Exclusions, Vec<FunctionArg>)> {
        let f = target.name();
        let mut exclusions = Exclusions::default();
        let mut rest = Vec::with_capacity(args.len());
        for arg in args {
            if let FunctionArg::Named {
                name,
                arg: FunctionArgExpr::Expr(expr),
                operator: FunctionArgOperator::RightArrow,
            } = &arg
            {
                let name = context.normalize_ident(name.clone());
                let slot = match name.as_str() {
                    _ if matches!(expr, ast::Expr::Function(_)) => None,
                    "exclude" => Some(&mut exclusions.nodes),
                    "exclude_edges" => Some(&mut exclusions.edges),
                    _ => None,
                };
                if let Some(slot) = slot {
                    if slot.replace(expr.clone()).is_some() {
                        return Err(plan(format!("{f}() was given '{name}' more than once")));
                    }
                    continue;
                }
            }
            rest.push(arg);
        }
        // NULL leaves nothing out.
        exclusions.nodes = exclusions.nodes.filter(|e| !is_null(e));
        exclusions.edges = exclusions.edges.filter(|e| !is_null(e));
        Ok((exclusions, rest))
    }

    /// `node`, leaving out the nodes and edges these give, each planned as
    /// a child of it.
    fn apply(
        self,
        node: GraphAlgorithmNode,
        function: &str,
        key: Option<&[String]>,
        context: &mut dyn RelationPlannerContext,
    ) -> Result<GraphAlgorithmNode> {
        match self.plans(
            &node.graph.clone(),
            &node.id_type.clone(),
            function,
            key,
            context,
        )? {
            Some((nodes, edges, excluded)) => node.with_exclusions(nodes, edges, excluded),
            None => Ok(node),
        }
    }

    /// The plans of the nodes and the edges these leave out of `graph`,
    /// whose node ids have type `id_type` (and are keys of the columns `key`
    /// when they have several), and the two as written; `None` when nothing
    /// is left out.
    #[allow(clippy::type_complexity)]
    fn plans(
        self,
        graph: &str,
        id_type: &DataType,
        function: &str,
        key: Option<&[String]>,
        context: &mut dyn RelationPlannerContext,
    ) -> Result<Option<(Option<Arc<LogicalPlan>>, Option<Arc<LogicalPlan>>, Excluded)>> {
        if self.nodes.is_none() && self.edges.is_none() {
            return Ok(None);
        }
        let ids = NodeIds {
            function,
            graph,
            id_type,
            key,
        };
        let mut excluded = Excluded {
            function: function.to_string(),
            ..Excluded::default()
        };
        let nodes = match self.nodes {
            Some(expr) => {
                excluded.nodes = Some(expr.to_string());
                excluded.nodes_from_query = matches!(expr, ast::Expr::Subquery(_));
                Some(Arc::new(ids.input(&EXCLUDE, expr, context)?))
            }
            None => None,
        };
        let edges = match self.edges {
            Some(ast::Expr::Subquery(query)) => {
                excluded.edges = Some(ast::Expr::Subquery(query.clone()).to_string());
                Some(Arc::new(ids.pairs(&EXCLUDE_EDGES, query, context)?))
            }
            Some(other) => {
                return Err(plan(format!(
                    "{function}(exclude_edges =>) must be a query of two columns, the source \
                     and destination ids of each edge, as exclude_edges => {EDGES_QUERY}; got \
                     {other}"
                )))
            }
            None => None,
        };
        Ok(Some((nodes, edges, excluded)))
    }
}

/// Plans a traversal's node-id arguments, for the graph `graph` whose node
/// ids have type `id_type`.
struct NodeIds<'a> {
    /// The function called, for messages.
    function: &'a str,
    graph: &'a str,
    id_type: &'a DataType,
    /// The key columns, when node ids are keys of several columns (see
    /// [`super::composite`]): an id is then given as a struct of them, and
    /// read as the key's text, which is what the index holds.
    key: Option<&'a [String]>,
}

impl NodeIds<'_> {
    /// `plan`, a query whose first `ids` columns are node ids, with each
    /// given as a struct as the text of that key.
    fn keyed(&self, param: &TraversalParam, plan: LogicalPlan, ids: usize) -> Result<LogicalPlan> {
        let Some(key) = self.key else {
            return Ok(plan);
        };
        for field in plan.schema().fields().iter().take(ids) {
            let ty = field.data_type();
            if !matches!(ty, DataType::Struct(_) | DataType::Null) {
                return Err(self.not_keys(param, key, &format!("a column of type {ty}")));
            }
        }
        super::composite::ids_as_text(plan, ids, key)
    }

    /// The node ids given to `param` are not keys of the columns `key`.
    fn not_keys(&self, param: &TraversalParam, key: &[String], got: &str) -> DataFusionError {
        let example: Vec<String> = key.iter().map(|c| format!("{c}: …")).collect();
        plan(format!(
            "{}({} =>): a node id of graph '{}' is a key of {} columns ({}); give each as a \
             struct, as {{{}}}; got {got}",
            self.function,
            param.name,
            self.graph,
            key.len(),
            super::composite::written(key),
            example.join(", ")
        ))
    }

    /// [`Self::values`] for keys of several columns: each element a struct.
    fn key_values(
        &self,
        param: &TraversalParam,
        elems: Vec<ast::Expr>,
        key: &[String],
        context: &mut dyn RelationPlannerContext,
    ) -> Result<LogicalPlan> {
        let empty = Arc::new(DFSchema::empty());
        let simplifier = ExprSimplifier::new(
            SimplifyContext::builder()
                .with_schema(Arc::clone(&empty))
                .build(),
        );
        let rows = elems
            .into_iter()
            .map(|e| {
                let written = e.to_string();
                let not_a_key = |_: DataFusionError| self.not_keys(param, key, &written);
                let expr = context.sql_to_expr(e, &empty).map_err(not_a_key)?;
                let text = match expr.get_type(&empty).map_err(not_a_key)? {
                    DataType::Null => Expr::Literal(ScalarValue::Utf8(None), None),
                    DataType::Struct(given) => {
                        super::composite::struct_as_text(expr, &given, key).map_err(not_a_key)?
                    }
                    _ => return Err(self.not_keys(param, key, &written)),
                };
                Ok(vec![simplifier.simplify(text).map_err(not_a_key)?])
            })
            .collect::<Result<Vec<_>>>()?;
        LogicalPlanBuilder::values(rows).and_then(LogicalPlanBuilder::build)
    }

    /// The plan of the node-id argument `expr` to `param`: one column (see
    /// the module docs).
    fn input(
        &self,
        param: &TraversalParam,
        expr: ast::Expr,
        context: &mut dyn RelationPlannerContext,
    ) -> Result<LogicalPlan> {
        let (f, p) = (self.function, param.name);
        match expr {
            ast::Expr::Subquery(query) if param.ty == TraversalParamType::Pairs => {
                self.pairs(param, query, context)
            }
            other if param.ty == TraversalParamType::Pairs => Err(plan(format!(
                "{f}({p} =>) must be a query of two columns of node ids, as {p} => \
                 {PAIRS_QUERY}; got {other}"
            ))),
            ast::Expr::Subquery(query) if param.ty == TraversalParamType::Labels => {
                self.pairs(param, query, context)
            }
            other if param.ty == TraversalParamType::Labels => Err(plan(format!(
                "{f}({p} =>) must be a query of two columns, node ids then {}s, as {p} => {}; \
                 got {other}",
                param.label_word(),
                param.labels_query()
            ))),
            ast::Expr::Subquery(query) => {
                let subquery = context
                    .plan(TableFactor::Derived {
                        lateral: false,
                        subquery: query,
                        alias: None,
                        sample: None,
                    })
                    .map_err(|e| {
                        plan(format!(
                            "{f}({p} =>): {}",
                            crate::user_message(&e).replace('\n', " ")
                        ))
                    })?;
                let subquery = self.keyed(param, subquery, 1)?;
                let columns = subquery.schema().fields().len();
                let weighted = param.ty == TraversalParamType::WeightedNodes;
                if weighted && columns == 2 {
                    let ty = subquery.schema().field(1).data_type();
                    if !ty.is_numeric() && ty != &DataType::Null {
                        return Err(plan(format!(
                            "{f}({p} =>): the second column, the weight of each node, must be a \
                             number; got a column of type {ty}"
                        )));
                    }
                } else if weighted && columns != 1 {
                    return Err(plan(format!(
                        "{f}({p} =>) must be a query of one column of node ids, or of two, node \
                         ids then weights, as {p} => {}; it returns {columns} columns",
                        traversal::WEIGHTED_NODES_QUERY
                    )));
                } else if columns != 1 {
                    return Err(plan(format!(
                        "{f}({p} =>) must be a query of one column of node ids; it returns \
                         {columns} columns"
                    )));
                }
                // Its values are cast when the node runs; its type must be
                // one node ids may have.
                let ty = subquery.schema().field(0).data_type();
                if !traversal::is_node_id_type(ty, self.id_type) {
                    return Err(self.not_ids(param, &format!("a query of type {ty}")));
                }
                Ok(subquery)
            }
            ast::Expr::Array(array) => {
                if param.ty == TraversalParamType::Node {
                    return Err(plan(format!(
                        "{f}({p} =>) takes one node id, not a list; got {array}"
                    )));
                }
                self.values(param, array.elem, context)
            }
            one => self.values(param, vec![one], context),
        }
    }

    /// A `VALUES` plan of the node ids `elems`, one row each, each value
    /// cast to the graph's id type here, one at a time, so a list of several
    /// types (`[0, 'a']`) is checked value by value rather than coerced to
    /// one type; an empty relation for none.
    fn values(
        &self,
        param: &TraversalParam,
        elems: Vec<ast::Expr>,
        context: &mut dyn RelationPlannerContext,
    ) -> Result<LogicalPlan> {
        let (f, p) = (self.function, param.name);
        if elems.is_empty() {
            return no_ids(1);
        }
        if let Some(key) = self.key {
            return self.key_values(param, elems, key, context);
        }
        if let Some(ids) = self.literal_ids(&elems) {
            return ids;
        }
        let empty = Arc::new(DFSchema::empty());
        let simplifier = ExprSimplifier::new(
            SimplifyContext::builder()
                .with_schema(Arc::clone(&empty))
                .build(),
        );
        let rows = elems
            .into_iter()
            .map(|e| {
                let written = e.to_string();
                let hint = match &e {
                    ast::Expr::Identifier(i) => {
                        format!(
                            " (a string id is quoted: '{}')",
                            i.value.replace('\'', "''")
                        )
                    }
                    _ => String::new(),
                };
                let not_an_id = |err: DataFusionError| {
                    plan(format!(
                        "{f}({p} =>): {written} is not a node id{hint}: {}",
                        crate::user_message(&err).replace('\n', " ")
                    ))
                };
                // Constants are folded, so `-1` and `CAST(...)` are values.
                let expr = context
                    .sql_to_expr(e, &empty)
                    .and_then(|expr| simplifier.simplify(expr))
                    .map_err(not_an_id)?;
                let ty = expr.get_type(&empty).map_err(not_an_id)?;
                if !castable(&ty, self.id_type) {
                    return Err(self.not_ids(param, &format!("{written}, of type {ty}")));
                }
                // A float, a boolean or a date would cast, but is refused
                // (#271): the value alone says what is wrong.
                if !traversal::is_node_id_type(&ty, self.id_type) {
                    return Err(self.not_ids(param, &written));
                }
                let expr = match expr {
                    Expr::Literal(value, metadata) => {
                        // Exactly an integer: Arrow's cast would trim ' 1'.
                        if let (DataType::Int64, Some(Some(text))) =
                            (self.id_type, value.try_as_str())
                        {
                            if !traversal::is_integer_text(text) {
                                return Err(self.not_ids(param, &written));
                            }
                        }
                        let value = value
                            .cast_to(self.id_type)
                            .map_err(|_| self.not_ids(param, &written))?;
                        Expr::Literal(value, metadata)
                    }
                    // Not a constant (random() and the like): cast when the
                    // node runs.
                    other => other.cast_to(self.id_type, &empty)?,
                };
                Ok(vec![expr])
            })
            .collect::<Result<Vec<_>>>()?;
        LogicalPlanBuilder::values(rows).and_then(LogicalPlanBuilder::build)
    }

    /// A long list of plain literals (`[3, 17, …]`, `['a', 'b', …]`) as a
    /// scan of one column in memory, already of the graph's id type: the
    /// same rows [`Self::values`] plans as `VALUES`, without planning,
    /// simplifying and optimizing an expression per id. The Graph view asks
    /// for the edges among thousands of nodes this way (#432), where the
    /// expressions cost several times the traversal.
    ///
    /// `None` for a short list, whose plan stays the `VALUES` that `EXPLAIN`
    /// has always shown, and for a list with any element that is not a
    /// literal id of the graph's type: [`Self::values`] then plans it, and
    /// words its errors.
    fn literal_ids(&self, elems: &[ast::Expr]) -> Option<Result<LogicalPlan>> {
        if elems.len() < LITERAL_IDS_MIN {
            return None;
        }
        // An integer as written, with its sign.
        fn integer(e: &ast::Expr) -> Option<i64> {
            match e {
                ast::Expr::Value(v) => match &v.value {
                    Value::Number(text, false) => text.parse().ok(),
                    _ => None,
                },
                ast::Expr::UnaryOp {
                    op: UnaryOperator::Minus,
                    expr,
                } => match expr.as_ref() {
                    ast::Expr::Value(v) => match &v.value {
                        Value::Number(text, false) => format!("-{text}").parse().ok(),
                        _ => None,
                    },
                    _ => None,
                },
                _ => None,
            }
        }
        fn string(e: &ast::Expr) -> Option<&str> {
            match e {
                ast::Expr::Value(v) => match &v.value {
                    Value::SingleQuotedString(text) => Some(text),
                    _ => None,
                },
                _ => None,
            }
        }
        let column: ArrayRef = match self.id_type {
            DataType::Int64 => Arc::new(
                elems
                    .iter()
                    .map(|e| {
                        integer(e).or_else(|| {
                            string(e)
                                .filter(|text| traversal::is_integer_text(text))
                                .and_then(|text| text.parse().ok())
                        })
                    })
                    .collect::<Option<Int64Array>>()?,
            ),
            _ => Arc::new(StringArray::from(
                elems
                    .iter()
                    .map(|e| {
                        string(e)
                            .map(str::to_string)
                            .or_else(|| integer(e).map(|i| i.to_string()))
                    })
                    .collect::<Option<Vec<String>>>()?,
            )),
        };
        let schema = Arc::new(Schema::new(vec![Field::new(
            "id",
            self.id_type.clone(),
            false,
        )]));
        let plan = RecordBatch::try_new(Arc::clone(&schema), vec![column])
            .map_err(|e| DataFusionError::ArrowError(Box::new(e), None))
            .and_then(|batch| MemTable::try_new(schema, vec![vec![batch]]))
            .and_then(|table| {
                LogicalPlanBuilder::scan(NODE_IDS_TABLE, provider_as_source(Arc::new(table)), None)
            })
            .and_then(LogicalPlanBuilder::build);
        Some(plan)
    }

    /// The plan of the query given to `param`, of two columns of node ids:
    /// `exclude_edges =>`'s source and destination ids of each edge, or
    /// `pairs =>`'s two nodes of each pair; or `communities =>`'s node ids
    /// and their labels, which may be of any type.
    fn pairs(
        &self,
        param: &TraversalParam,
        query: Box<ast::Query>,
        context: &mut dyn RelationPlannerContext,
    ) -> Result<LogicalPlan> {
        let (f, p) = (self.function, param.name);
        let (columns_of, example) = match param.ty {
            TraversalParamType::Pairs => (" of node ids".to_string(), PAIRS_QUERY),
            TraversalParamType::Labels => (
                format!(", node ids then {}s", param.label_word()),
                param.labels_query(),
            ),
            _ => (
                ", the source and destination ids of each edge".to_string(),
                EDGES_QUERY,
            ),
        };
        let pairs = context
            .plan(TableFactor::Derived {
                lateral: false,
                subquery: query,
                alias: None,
                sample: None,
            })
            .map_err(|e| {
                plan(format!(
                    "{f}({p} =>): {}",
                    crate::user_message(&e).replace('\n', " ")
                ))
            })?;
        let columns = pairs.schema().fields().len();
        if columns != 2 {
            return Err(plan(format!(
                "{f}({p} =>) must be a query of two columns{columns_of}, as {p} => {example}; it \
                 returns {columns} columns"
            )));
        }
        let ids = match param.ty {
            TraversalParamType::Labels => 1,
            _ => 2,
        };
        let pairs = self.keyed(param, pairs, ids)?;
        for field in pairs.schema().fields().iter().take(ids) {
            let ty = field.data_type();
            if !traversal::is_node_id_type(ty, self.id_type) {
                return Err(self.not_ids(param, &format!("a column of type {ty}")));
            }
        }
        Ok(pairs)
    }

    /// The node ids given to `param` are not of the graph's id type: `got`
    /// says what they are.
    fn not_ids(&self, param: &TraversalParam, got: &str) -> DataFusionError {
        plan(traversal::not_node_ids(
            self.function,
            param,
            self.graph,
            self.id_type,
            got,
        ))
    }
}

/// Names a call might give the vertex or edge table by, which it takes by
/// position instead.
const PAIR_NAMES: &[&str] = &[
    "vertex",
    "vertices",
    "vertex_table",
    "vertex_label",
    "edge",
    "edges",
    "edge_table",
    "edge_label",
];

/// From this many elements, a list of literal node ids is planned as a
/// column in memory, not as `VALUES` (see [`NodeIds::literal_ids`]).
const LITERAL_IDS_MIN: usize = 65;

/// The name of that column's table in a plan.
const NODE_IDS_TABLE: &str = "node_ids";

/// Whether values of type `from` can be node ids of type `id_type`: NULL, or
/// a type Arrow casts to it.
fn castable(from: &DataType, id_type: &DataType) -> bool {
    from == &DataType::Null || can_cast_types(from, id_type)
}

/// The arguments of a call by DuckPGQ's name `d`, after the graph: the
/// parameters `d` fixes added, and refused when the call gives one.
fn duckpgq_args(
    d: &DuckPgqName,
    mut args: Vec<FunctionArg>,
    context: &dyn RelationPlannerContext,
) -> Result<Vec<FunctionArg>> {
    for arg in &args {
        if let FunctionArg::Named { name, .. } = arg {
            if let Some(why) = d.fixed_param(&context.normalize_ident(name.clone())) {
                return Err(plan(why));
            }
        }
    }
    args.extend(d.fixed.iter().map(|(name, value)| FunctionArg::Named {
        name: ast::Ident::new(*name),
        arg: FunctionArgExpr::Expr(ast::Expr::value(ast::Value::SingleQuotedString(
            value.to_string(),
        ))),
        operator: FunctionArgOperator::RightArrow,
    }));
    Ok(args)
}

/// "there is no graph function 'pagerenk'; did you mean 'pagerank'?", with
/// `prefix` before it (for a call nested in `algorithms()`).
fn no_such_function(name: &str, prefix: &str, candidates: Vec<&str>) -> DataFusionError {
    let hint = did_you_mean(name, candidates.iter().copied())
        .map(|s| format!("; did you mean '{s}'?"))
        .unwrap_or_else(|| format!(". The graph functions are: {}", candidates.join(", ")));
    plan(format!("{prefix}there is no graph function '{name}'{hint}"))
}

/// The edges' times and the constants they are compared with, of a call to
/// `spec` given `args` (none NULL): the times' columns are added to
/// `columns`, planned over the edge table and of one type, which is given with
/// the constants: each one's parameter, how messages name it, and what it is.
#[allow(clippy::type_complexity)]
fn edge_times(
    spec: &'static TraversalSpec,
    args: Vec<(&'static TraversalParam, ast::Expr)>,
    columns: &mut WeightSet,
    context: &mut dyn RelationPlannerContext,
) -> Result<(Vec<(&'static str, String, Constant)>, DataType)> {
    let f = spec.name;
    let (mut given, constants): (Vec<_>, Vec<_>) = args
        .into_iter()
        .partition(|(p, _)| p.ty == TraversalParamType::Time);
    // Departures come before arrivals, as the spec has them.
    given.sort_by_key(|(p, _)| spec.params.iter().position(|q| q.name == p.name));
    let names: Vec<&str> = given.iter().map(|(p, _)| p.name).collect();
    match names[..] {
        ["time"] | ["departs", "arrives"] => {}
        _ if spec.param("departs").is_some() => {
            let got = match names.is_empty() {
                true => String::new(),
                false => format!("; got '{}'", names.join("' and '")),
            };
            return Err(plan(format!(
                "{f}() needs the edges' times: 'time', or 'departs' and 'arrives' for edges that \
                 take time to cross{got}"
            )));
        }
        _ => {
            return Err(traversal::missing_param(
                spec,
                spec.param("time").expect("times"),
            ))
        }
    }
    let mut planned = Vec::with_capacity(given.len());
    for (p, expr) in given {
        let written = expr.to_string();
        let argument = format!("{f}({} => {written})", p.name);
        let expr = context.sql_to_expr(expr, &columns.schema);
        let (expr, of) = expr
            .and_then(|e| e.get_type(&columns.schema).map(|t| (e, t)))
            .map_err(|e| {
                plan(format!(
                    "{argument}: {}",
                    crate::user_message(&e).replace('\n', " ")
                ))
            })?;
        let ty = times::read_as(&of).ok_or_else(|| {
            plan(format!(
                "{argument}: a time must be a number, a date, a timestamp or a time of day; the \
                 expression is of type {of} (CAST it, such as CAST({written} AS TIMESTAMP))"
            ))
        })?;
        planned.push((expr, of, ty, written));
    }
    let mut ty = planned[0].2.clone();
    if let Some((_, _, other, _)) = planned.get(1) {
        ty = times::common(&ty, other).ok_or_else(|| {
            plan(format!(
                "{f}(): 'departs' is of type {ty} and 'arrives' of type {other}, which do not \
                 compare"
            ))
        })?;
    }
    columns.times = true;
    for (expr, of, _, written) in planned {
        let expr = match of == ty {
            true => expr,
            false => expr.cast_to(&ty, &columns.schema)?,
        };
        columns.exprs.push(expr);
        columns.written.push(written);
    }
    let constants = constants
        .into_iter()
        .map(|(p, expr)| {
            let argument = format!("{f}({} => {expr})", p.name);
            let value = constant(p.name, &argument, expr, context)?;
            if let (Constant::Query(plan), TraversalParamType::TimeBound) = (&value, p.ty) {
                times::check_bound(&argument, plan.schema().field(0).data_type(), &ty)?;
            }
            Ok((p.name, argument, value))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((constants, ty))
}

/// What a constant argument is.
enum Constant {
    /// A value the statement gives.
    Value(ScalarValue),
    /// A plan of one column and at most one row, no row being NULL: a query,
    /// or an expression with one or with a column of a table before a
    /// `LATERAL` call. Its value is read each time the statement runs.
    Query(LogicalPlan),
}

/// The value of `expr`, the argument to `param`: one for the whole call, so no
/// column of the edges. Nor does it call a function that changes from run to
/// run, such as `now()`: the value of an expression without a query is found
/// here, where a view over the call would keep it. `argument` is how messages
/// name it.
fn constant(
    param: &str,
    argument: &str,
    expr: ast::Expr,
    context: &mut dyn RelationPlannerContext,
) -> Result<Constant> {
    let message = |e: DataFusionError| crate::user_message(&e).replace('\n', " ");
    let select = match &expr {
        _ if !has_subquery(&expr) => {
            let empty = Arc::new(DFSchema::empty());
            let simplifier = ExprSimplifier::new(
                SimplifyContext::builder()
                    .with_schema(Arc::clone(&empty))
                    .build(),
            );
            let folded = context
                .sql_to_expr(expr.clone(), &empty)
                .and_then(|e| simplifier.coerce(e, &empty))
                .and_then(|e| simplifier.simplify(e))
                .map_err(|e| {
                    plan(format!(
                        "{argument} must be a constant: {}. For a value from the data, give a \
                         query of one value: {param} => (SELECT ... FROM ...)",
                        message(e).trim_end_matches('.')
                    ))
                })?;
            match folded {
                Expr::Literal(value, _) => return Ok(Constant::Value(value)),
                e if e.contains_outer() && changing_function(&expr, context).is_none() => {
                    select_of(expr)?
                }
                _ => return Err(plan(format!("{argument} must be a constant"))),
            }
        }
        _ => {
            if let Some(function) = changing_function(&expr, context) {
                return Err(plan(format!(
                    "{argument} must not call {function}(), whose value changes from run to run"
                )));
            }
            match expr {
                ast::Expr::Subquery(query) => query,
                expr => select_of(expr)?,
            }
        }
    };
    let query = context
        .plan(TableFactor::Derived {
            lateral: false,
            subquery: select,
            alias: None,
            sample: None,
        })
        .map_err(|e| plan(format!("{argument}: {}", message(e))))?;
    match query.schema().fields().len() {
        1 => Ok(Constant::Query(query)),
        columns => Err(plan(format!(
            "{argument} must be a query of one value; it returns {columns} columns"
        ))),
    }
}

/// The query `SELECT expr`.
fn select_of(expr: ast::Expr) -> Result<Box<ast::Query>> {
    let mut query = Parser::new(&crate::UrsaDialect::default())
        .try_with_sql("SELECT 1")
        .and_then(|mut p| p.parse_query())?;
    if let ast::SetExpr::Select(select) = query.body.as_mut() {
        select.projection = vec![ast::SelectItem::UnnamedExpr(expr)];
    }
    Ok(query)
}

/// The first function called in `expr`, its queries included, that may give
/// another value on another run: `now`, `random`.
fn changing_function(expr: &ast::Expr, context: &dyn RelationPlannerContext) -> Option<String> {
    let found = ast::visit_expressions(expr, |e| {
        if let ast::Expr::Function(call) = e {
            if let [ast::ObjectNamePart::Identifier(name)] = call.name.0.as_slice() {
                let name = context.normalize_ident(name.clone());
                let function = context.context_provider().get_function_meta(&name);
                if function.is_some_and(|f| f.signature().volatility != Volatility::Immutable) {
                    return ControlFlow::Break(name);
                }
            }
        }
        ControlFlow::Continue(())
    });
    match found {
        ControlFlow::Break(name) => Some(name),
        ControlFlow::Continue(()) => None,
    }
}

/// The distinct weight expressions of one node, over its edge table, or the
/// edges' times ([`edge_times`]).
struct WeightSet {
    /// The edge table's schema, which a weight expression is planned against.
    schema: DFSchema,
    exprs: Vec<Expr>,
    /// Each expression as written, for `EXPLAIN`.
    written: Vec<String>,
    /// Whether the expressions are times, not weights.
    times: bool,
}

impl WeightSet {
    fn new(schema: DFSchema) -> Self {
        Self {
            schema,
            exprs: Vec::new(),
            written: Vec::new(),
            times: false,
        }
    }

    /// The index of `weight =>` `arg` of a call to `function`, planned over the
    /// edge table and deduplicated; `None` for `NULL` (unweighted).
    fn add(
        &mut self,
        function: &str,
        arg: ast::Expr,
        context: &mut dyn RelationPlannerContext,
    ) -> Result<Option<usize>> {
        if matches!(&arg, ast::Expr::Value(v) if v.value == Value::Null) {
            return Ok(None);
        }
        let written = arg.to_string();
        let context_error = |e: DataFusionError| {
            plan(format!(
                "{function}(weight => {written}): {}",
                crate::user_message(&e).replace('\n', " ")
            ))
        };
        let expr = context
            .sql_to_expr(arg, &self.schema)
            .map_err(context_error)?;
        let data_type = expr.get_type(&self.schema).map_err(context_error)?;
        if !is_numeric(&data_type) {
            return Err(plan(format!(
                "{function}(weight => {written}): weight expression must be numeric; it \
                 produced a column of type {data_type} (a string or other non-numeric column \
                 cannot be a weight)"
            )));
        }
        if let Some(i) = self.exprs.iter().position(|e| *e == expr) {
            return Ok(Some(i));
        }
        self.exprs.push(expr);
        self.written.push(written);
        Ok(Some(self.exprs.len() - 1))
    }
}

/// Whether a weight expression of type `t` can be cast to `f64` as a number.
fn is_numeric(t: &DataType) -> bool {
    use DataType::*;
    matches!(
        t,
        Int8 | Int16
            | Int32
            | Int64
            | UInt8
            | UInt16
            | UInt32
            | UInt64
            | Float16
            | Float32
            | Float64
            | Decimal32(_, _)
            | Decimal64(_, _)
            | Decimal128(_, _)
            | Decimal256(_, _)
    )
}

/// The call to `spec` with the named arguments `args`: literals, and a weight
/// expression. `prefix` comes before every message (for a nested call). The
/// last value is whether the call takes a `direction`, was given none, and so
/// runs with the default `'out'` (URSA-149).
fn resolve_call(
    spec: &'static FunctionSpec,
    args: Vec<FunctionArg>,
    context: &mut dyn RelationPlannerContext,
    weights: &mut WeightSet,
    prefix: &str,
) -> Result<(Call, Option<usize>, bool)> {
    let in_context = |e: DataFusionError| match e {
        DataFusionError::Plan(m) => plan(format!("{prefix}{m}")),
        other => other,
    };
    let mut literals = Vec::new();
    let mut weight: Option<Option<usize>> = None;
    for arg in args {
        match arg {
            FunctionArg::Named {
                name,
                arg,
                operator: FunctionArgOperator::RightArrow,
            } => {
                let name = context.normalize_ident(name);
                if name == "weight" && spec.weighted() {
                    if weight.is_some() {
                        return Err(plan(format!(
                            "{prefix}{}() was given 'weight' more than once",
                            spec.name
                        )));
                    }
                    let FunctionArgExpr::Expr(expr) = arg else {
                        return Err(plan(format!(
                            "{prefix}{}(weight =>) must be an expression over the edge \
                             table's columns; got {arg}",
                            spec.name
                        )));
                    };
                    weight = Some(weights.add(spec.name, expr, context).map_err(in_context)?);
                    continue;
                }
                // An unknown name is the better message than its value's form.
                let known = name == "dtype" || functions::sql_params(spec).any(|p| p.name == name);
                if !known {
                    // Inside `algorithms()` they are the outer call's.
                    let also = match prefix {
                        "" => partition::CALL_PARAMS,
                        _ => &[],
                    };
                    return Err(in_context(functions::unknown_param(
                        spec,
                        &name,
                        Some(given(&arg)),
                        also,
                    )));
                }
                let takes_list = spec
                    .param(&name)
                    .is_some_and(|p| p.ty == ParamType::NumberList);
                let list = takes_list.then(|| list_literal(&arg)).flatten();
                let value = list.or_else(|| literal(&arg)).ok_or_else(|| {
                    plan(format!(
                        "{prefix}{}({name} =>) must be a literal (a number, a string, a \
                         boolean or NULL); got {arg}",
                        spec.name
                    ))
                })?;
                literals.push((name, value));
            }
            other => {
                let write = if prefix.is_empty() {
                    signature(spec)
                } else {
                    nested_signature(spec)
                };
                return Err(plan(format!(
                    "{prefix}{}() takes its parameters by name, as name => value; got {other}. \
                     Write {write}",
                    spec.name
                )));
            }
        }
    }
    let assumed_direction = functions::assumes_out(spec, literals.iter().map(|(n, _)| n.as_str()));
    let call = functions::resolve(spec, &literals).map_err(in_context)?;
    let weight = weight.flatten();
    if let (Call::ClusteringCoefficient { mode }, Some(_)) = (call, weight) {
        if mode != "undirected" {
            return Err(plan(format!(
                "{prefix}{}(mode => '{mode}') takes no weight; only mode => 'undirected' does",
                spec.name
            )));
        }
    }
    Ok((call, weight, assumed_direction))
}

/// The outputs of `algorithms(g, ...)`: each argument a nested call to a
/// per-node function, `f(...)` or `name => f(...)`.
fn algorithms(
    args: Vec<FunctionArg>,
    context: &mut dyn RelationPlannerContext,
    weights: &mut WeightSet,
) -> Result<Vec<Output>> {
    let prefix = format!("{ALGORITHMS}(): ");
    let per_node = || {
        functions::specs()
            .filter(|s| is_per_node(s) && !s.reads_attribute())
            .map(|s| s.name)
    };
    let args = named_args(args);
    let mut outputs = Vec::new();
    for arg in &args {
        let (key, inner) = match arg {
            FunctionArg::Named {
                name,
                arg,
                operator: FunctionArgOperator::RightArrow,
            } => (Some(context.normalize_ident(name.clone())), arg),
            FunctionArg::Unnamed(arg) => (None, arg),
            other => {
                return Err(plan(format!(
                    "{prefix}each argument after the graph is a call to a per-node graph \
                     function, as degree() or name => louvain(seed => 1); got {other}"
                )))
            }
        };
        let function = match inner {
            FunctionArgExpr::Expr(ast::Expr::Function(f)) => f,
            other => {
                // A bare function name: say how to call it.
                let hint = match other {
                    FunctionArgExpr::Expr(ast::Expr::Identifier(i))
                        if functions::lookup(&context.normalize_ident(i.clone())).is_some() =>
                    {
                        format!(" (write {}())", context.normalize_ident(i.clone()))
                    }
                    // `excludes => [...]`: near a parameter of the call.
                    _ => key
                        .as_deref()
                        .and_then(|k| {
                            let near = |p: &&TraversalParam| {
                                functions::suggest(
                                    k,
                                    Some(given(inner)),
                                    &[(p.name, &|g| p.takes(g))],
                                )
                            };
                            partition::CALL_PARAMS.iter().find_map(near)
                        })
                        .map(|name| format!("; did you mean '{name}'?"))
                        .unwrap_or_default(),
                };
                return Err(plan(format!(
                    "{prefix}each argument after the graph is a call to a per-node graph \
                     function, as degree() or name => louvain(seed => 1); got {arg}{hint}"
                )));
            }
        };
        let name = match function.name.0.as_slice() {
            [part] => part.as_ident().map(|i| context.normalize_ident(i.clone())),
            _ => None,
        }
        .unwrap_or_else(|| function.name.to_string());
        if let Some(t) = traversal::lookup(&name) {
            return Err(plan(format!(
                "{prefix}{name}() is a traversal, which returns rows of its own, not one per \
                 node; call it on its own: SELECT * FROM {}",
                t.signature()
            )));
        }
        // DuckPGQ's names run here too (#298), with their own column.
        let compat = functions::duckpgq(&name);
        let Some(spec) = functions::lookup(&name).or(compat.map(DuckPgqName::spec)) else {
            return Err(no_such_function(&name, &prefix, per_node().collect()));
        };
        if functions::is_per_edge(spec) {
            return Err(plan(format!(
                "{prefix}{name}() returns one row per edge it finds, not one per node; call it \
                 on its own: SELECT * FROM {name}(<graph>)"
            )));
        }
        if !is_per_node(spec) {
            return Err(plan(format!(
                "{prefix}{name}() is a statistic, with one row for the whole graph, not one \
                 per node; call it on its own: SELECT * FROM {name}(<graph>)"
            )));
        }
        if spec.reads_attribute() {
            return Err(plan(format!(
                "{prefix}{name}() reads node values, so it runs on its own: SELECT * FROM {}; \
                 join its result on id",
                signature(spec)
            )));
        }
        let modified = function.uses_odbc_syntax
            || !matches!(function.parameters, FunctionArguments::None)
            || function.filter.is_some()
            || function.null_treatment.is_some()
            || function.over.is_some()
            || !function.within_group.is_empty();
        let nested_args = match &function.args {
            FunctionArguments::List(list)
                if !modified && list.duplicate_treatment.is_none() && list.clauses.is_empty() =>
            {
                named_args(list.args.clone())
            }
            FunctionArguments::None if !modified => Vec::new(),
            _ => {
                return Err(plan(format!(
                    "{prefix}{name}() is called with named parameters only; got {function}. \
                     Write {}",
                    nested_signature(spec)
                )))
            }
        };
        // The graph goes once, to algorithms() itself.
        if let Some(FunctionArg::Unnamed(FunctionArgExpr::Expr(ast::Expr::Identifier(_)))) =
            nested_args.first()
        {
            return Err(plan(format!(
                "{prefix}{name}() takes its parameters by name, as name => value; got {}. \
                 The graph is algorithms()'s first argument only: write {}",
                nested_args[0],
                nested_signature(spec)
            )));
        }
        let nested_args = match compat {
            Some(d) => duckpgq_args(d, nested_args, context)
                .map_err(|e| plan(format!("{prefix}{}", crate::user_message(&e))))?,
            None => nested_args,
        };
        // The optional node values are one call's.
        if functions::takes_node_weights(spec) && gives_values(spec, &nested_args, context) {
            return Err(plan(format!(
                "{prefix}{name}() given node values runs on its own: SELECT * FROM {}; join its \
                 result on id",
                signature(spec)
            )));
        }
        let nested_args = without_values(spec, nested_args, context);
        let (call, weight, assumed_direction) =
            resolve_call(spec, nested_args, context, weights, &prefix)?;
        // DuckPGQ's names take 'out' as written, with no notice.
        let assumed_direction = assumed_direction && compat.is_none();
        let several = spec.outputs.len() > 1;
        for (field, o) in spec.outputs.iter().enumerate() {
            let column = match (&key, several, compat) {
                (Some(key), true, _) => format!("{key}_{}", o.name),
                (Some(key), false, _) => key.clone(),
                (None, _, Some(d)) => d.column.to_string(),
                (None, _, None) => o.name.to_string(),
            };
            outputs.push(Output {
                name: column,
                call,
                field,
                weight,
                assumed_direction,
            });
        }
    }
    if outputs.is_empty() {
        return Err(plan(format!(
            "{ALGORITHMS}() needs at least one call after the graph: {ALGORITHMS_SIGNATURE}"
        )));
    }
    let mut seen = HashSet::new();
    for o in &outputs {
        if o.name == "id" {
            return Err(plan(format!(
                "{prefix}no column can be named 'id', which holds the node ids; give \
                 {}() another name with name => {}(...)",
                o.call.name(),
                o.call.name()
            )));
        }
        if !seen.insert(o.name.as_str()) {
            return Err(plan(format!(
                "{prefix}two columns are named '{}'; give each call its own name, as in \
                 in_degree => degree(direction => 'in'), out_degree => degree()",
                o.name
            )));
        }
    }
    Ok(outputs)
}

/// The node for `outputs` over the edge table `edges` of `graph`.
fn node(
    graph: &GraphDef,
    edges: LogicalPlan,
    vertices: Option<LogicalPlan>,
    weights: WeightSet,
    outputs: Vec<Output>,
    per_node: bool,
) -> Result<GraphAlgorithmNode> {
    let edges = edge_inputs(graph, edges, vertices, weights)?;
    GraphAlgorithmNode::try_new(
        graph.name.clone(),
        Arc::new(edges.input),
        edges.weighted,
        edges.vertices,
        None,
        edges.source,
        edges.destination,
        edges.weights,
        outputs,
        per_node,
        vertex_label(graph),
    )
}

/// The element name of `graph`'s vertex table, if it has one: the label of
/// its node keys in a result's field metadata (`provenance`).
fn vertex_label(graph: &GraphDef) -> Option<String> {
    graph.vertices.as_ref().map(|v| v.name.clone())
}

/// A graph node's edge inputs: the edge table projected to the endpoints, and
/// to the endpoints and weights when there are weights (see `node`); and the
/// vertex keys, when the graph has a vertex table.
struct EdgeInputs {
    input: LogicalPlan,
    weighted: Option<Arc<LogicalPlan>>,
    vertices: Option<Arc<LogicalPlan>>,
    source: Expr,
    destination: Expr,
    /// The weight expressions, as written.
    weights: Vec<String>,
}

/// The edge inputs of a node over the edge table `edges` of `graph`, whose
/// vertex keys are `vertices` if it has a vertex table.
fn edge_inputs(
    graph: &GraphDef,
    edges: LogicalPlan,
    vertices: Option<LogicalPlan>,
    weights: WeightSet,
) -> Result<EdgeInputs> {
    let table = graph.edges.table.clone();
    let column = |name: &str| Expr::Column(Column::new(Some(table.clone()), name));
    let (source, destination) = (
        column(&graph.edges.source),
        column(&graph.edges.destination),
    );
    let no_endpoints = |e: DataFusionError| {
        DataFusionError::Plan(format!(
            "graph '{}': the edge table '{table}' has no column for its edges' source '{}' and \
             destination '{}': {}",
            graph.name,
            graph.edges.source,
            graph.edges.destination,
            crate::user_message(&e)
        ))
    };
    let input = LogicalPlanBuilder::from(edges.clone())
        .project(vec![source.clone(), destination.clone()])
        .map_err(no_endpoints)?
        .build()?;
    if let (Some(keys), Some(v)) = (&vertices, &graph.vertices) {
        let id_type = endpoint_id_type(&graph.name, &input, &source, &destination)?;
        check_key_type(&graph.name, &v.table, keys, &id_type)?;
    }
    let weighted = if weights.exprs.is_empty() {
        None
    } else {
        let mut exprs = vec![
            source.clone().alias(WEIGHTED_SOURCE),
            destination.clone().alias(WEIGHTED_DESTINATION),
        ];
        exprs.extend(weights.exprs.into_iter().enumerate().map(|(i, e)| {
            e.alias(match weights.times {
                true => time_column(i),
                false => weight_column(i),
            })
        }));
        Some(Arc::new(
            LogicalPlanBuilder::from(edges).project(exprs)?.build()?,
        ))
    };
    Ok(EdgeInputs {
        input,
        weighted,
        vertices: vertices.map(Arc::new),
        source,
        destination,
        weights: weights.written,
    })
}

/// The keys of the vertex tables `tables` (each once), as one column of the
/// node id type `id_type`, each table's keys in its own order: the nodes of a
/// graph with a vertex table (#311). `source_of` gives a table's source.
pub(super) fn keys_plan(
    tables: &[&VertexTable],
    id_type: &DataType,
    source_of: &dyn Fn(&TableReference) -> Result<Arc<dyn TableSource>>,
) -> Result<Option<LogicalPlan>> {
    let mut plan: Option<LogicalPlanBuilder> = None;
    for v in tables {
        let key = Expr::Column(Column::new(Some(v.table.clone()), &v.key));
        let scan = LogicalPlanBuilder::scan(v.table.clone(), source_of(&v.table)?, None)?;
        let key_type = key.get_type(scan.schema())?;
        let key = match key_type == *id_type {
            true => key,
            false => cast(key, id_type.clone()),
        };
        let keys = scan.project(vec![key.alias(VERTEX_KEY)])?.build()?;
        plan = Some(match plan {
            None => LogicalPlanBuilder::from(keys),
            Some(p) => p.union(keys)?,
        });
    }
    plan.map(LogicalPlanBuilder::build).transpose()
}

use super::vertex_keys::VERTEX_KEY;

/// The vertex keys `keys` (of the vertex table `table` of `graph`) are node
/// ids of the endpoints' type `id_type`: both integers or both strings.
fn check_key_type(
    graph: &str,
    table: &TableReference,
    keys: &LogicalPlan,
    id_type: &DataType,
) -> Result<()> {
    let key_type = keys.schema().field(0).data_type();
    if super::node::id_type(key_type).as_ref() == Some(id_type) {
        return Ok(());
    }
    Err(plan(format!(
        "graph '{graph}': the key of vertex table '{table}' is {key_type}, but the edge \
         endpoints are {id_type}; both must be integers or both strings"
    )))
}

impl GraphFunctions {
    /// The keys of `graph`'s vertex table, one column, if it has one: the
    /// graph's nodes (#311). Not yet cast to the node id type: the node casts
    /// them when it runs.
    fn vertex_keys(
        &self,
        graph: &GraphDef,
        context: &dyn RelationPlannerContext,
    ) -> Result<Option<LogicalPlan>> {
        let Some(v) = &graph.vertices else {
            return Ok(None);
        };
        let source = self.read_as(&graph.name, &v.table, context).map_err(|e| {
            plan(format!(
                "graph '{}': its vertex table cannot be read: {}",
                graph.name,
                crate::user_message(&e)
            ))
        })?;
        let key = Expr::Column(Column::new(Some(v.table.clone()), &v.key));
        let plan = LogicalPlanBuilder::scan(v.table.clone(), source, None)?
            .project(vec![key.alias(VERTEX_KEY)])
            .map_err(|e| {
                plan(format!(
                    "graph '{}': the vertex table '{}' has no key column '{}': {}",
                    graph.name,
                    v.table,
                    v.key,
                    crate::user_message(&e)
                ))
            })?
            .build()?;
        Ok(Some(plan))
    }

    /// The fields of `graph`'s node ids as a struct, when its keys have
    /// several columns (see [`super::composite`]): the key columns' names
    /// and types.
    fn id_key(
        &self,
        graph: &GraphDef,
        two: Option<&TwoTables>,
        context: &dyn RelationPlannerContext,
    ) -> Result<Option<Fields>> {
        let columns = match two {
            Some(tables) => [&tables.source, &tables.destination]
                .into_iter()
                .find(|v| !v.key_columns.is_empty())
                .map(|v| (&v.table, v.key_columns.as_slice())),
            None => graph.id_columns(),
        };
        let Some((table, columns)) = columns else {
            return Ok(None);
        };
        let schema = self.read_as(&graph.name, table, context)?.schema();
        super::composite::key_fields(table, &schema, columns).map(Some)
    }

    /// For each node variable of `lowered` whose key has several columns,
    /// and each path over such nodes, a NULL of the struct its ids are given
    /// as (see [`key_structs`]); empty for a graph without such keys.
    fn key_structs(
        &self,
        graph: &PropertyGraph,
        lowered: &super::pattern::Lowered,
        context: &dyn RelationPlannerContext,
    ) -> Result<HashMap<String, ast::Expr>> {
        use super::pattern::VariableKind;
        let mut keys = HashMap::new();
        if !graph.has_composite_keys() {
            return Ok(keys);
        }
        let default = graph.default_pair();
        let like = |label: Option<&str>| -> Result<Option<ast::Expr>> {
            let columns = match label {
                Some(label) => graph
                    .vertex_tables
                    .iter()
                    .find(|v| v.name == label && !v.key_columns.is_empty())
                    .map(|v| (&v.table, v.key_columns.as_slice())),
                None => default.as_ref().and_then(|d| d.id_columns()),
            };
            let Some((table, columns)) = columns else {
                return Ok(None);
            };
            let schema = self.read_as(&graph.name, table, context)?.schema();
            let fields = super::composite::key_fields(table, &schema, columns)?;
            parse_sql_expr(&super::composite::like_sql(&fields)).map(Some)
        };
        for v in &lowered.variables {
            if let VariableKind::Node { label, .. } = &v.kind {
                if let Some(like) = like(label.as_deref())? {
                    keys.insert(v.var.clone(), like);
                }
            }
        }
        for s in &lowered.segments {
            let Some(path) = &s.path else { continue };
            if let Some(like) = keys.get(&s.start).cloned() {
                keys.insert(path.clone(), like);
            }
        }
        Ok(keys)
    }

    /// What a function of two-mode graphs reads for an edge table between two
    /// vertex tables (see [`super::sides`]): the edges `edges`, the keys of
    /// both tables and the sides. Where one side's ids are integers and the
    /// other's strings, the edges' ends are both read as strings.
    fn two_sides(
        &self,
        tables: &TwoTables,
        edges: LogicalPlan,
        context: &dyn RelationPlannerContext,
    ) -> Result<(LogicalPlan, LogicalPlan, Sides)> {
        let def = &tables.def;
        let ends = [&def.edges.source, &def.edges.destination];
        let end_type = |name: &String| {
            let table = &def.edges.table;
            let field = edges.schema().field_with_qualified_name(table, name);
            field.map(|f| f.data_type().clone()).map_err(|e| {
                plan(format!(
                    "graph '{}': the edge table '{table}' has no column '{name}': {}",
                    def.name,
                    crate::user_message(&e)
                ))
            })
        };
        let types = [end_type(ends[0])?, end_type(ends[1])?];
        let source_of = |t: &TableReference| self.read_as(&def.name, t, context);
        let (sides, keys) = sides::sides(tables, types.each_ref(), &source_of)?;
        if sides[0].id_type == sides[1].id_type {
            return Ok((edges, keys, sides));
        }
        let to = sides::common_type(&sides);
        let columns = edges.schema().iter().map(|(table, field)| {
            let column = Expr::Column(Column::new(table.cloned(), field.name()));
            match ends.contains(&field.name()) {
                true => cast(column, to.clone()).alias_qualified(table.cloned(), field.name()),
                false => column,
            }
        });
        let columns: Vec<Expr> = columns.collect();
        let edges = LogicalPlanBuilder::from(edges).project(columns)?.build()?;
        Ok((edges, keys, sides))
    }

    /// `graph_table('<body>')`: SQL/PGQ's `GRAPH_TABLE ( body )` after Ursa's
    /// parser rewrote it (see [`super::pattern`]).
    ///
    /// The match is planned through the graph index where it can be (see
    /// [`super::pattern`]'s module docs); if that plan cannot be made, it is
    /// planned as joins, as it was before.
    fn plan_graph_table(
        &self,
        relation: TableFactor,
        context: &mut dyn RelationPlannerContext,
    ) -> Result<RelationPlanning> {
        let TableFactor::Table {
            args: Some(args),
            alias,
            ..
        } = relation
        else {
            unreachable!("matched by the caller")
        };
        let body = match args.args.as_slice() {
            [FunctionArg::Unnamed(FunctionArgExpr::Expr(ast::Expr::Value(v)))] => match &v.value {
                Value::SingleQuotedString(s) => s.clone(),
                _ => return Err(graph_table_usage()),
            },
            _ => return Err(graph_table_usage()),
        };
        let mut pattern = super::pattern::parse(&body)?;
        let rows = rows_of_a_path(&mut pattern, context)?;
        let named = pattern.graph.clone();
        let (pattern, kept) = paths_of_several_edges(pattern, &|| self.graph(&named), context)?;
        let graph = self.graph(&pattern.graph)?;
        let (pattern, graph, _unions) = self.edges_of_several_tables(pattern, graph, context)?;
        let pattern = paths_of_single_edges(pattern, context)?;
        let rows = match rows {
            Some(rows) => {
                let tables = self.tables_of_rows(&rows, &graph, context)?;
                Some((rows, tables))
            }
            None => None,
        };
        let _inside = InPattern::set(true);
        let analysis = self.analyze(&pattern, &graph, context)?;
        let plan = match analysis.usage == super::pattern::Usage::default() {
            true => self.plan_match(&pattern, &graph, &analysis, context)?,
            false => match self.plan_match(&pattern, &graph, &analysis, context) {
                Ok(plan) => plan,
                Err(_) => {
                    // Joins only; what the query reads still checks the
                    // properties of a variable over several tables (#412).
                    let joins = Analysis {
                        usage: super::pattern::Usage {
                            reads: analysis.usage.reads.clone(),
                            ..super::pattern::Usage::default()
                        },
                        ..analysis
                    };
                    self.plan_match(&pattern, &graph, &joins, context)?
                }
            },
        };
        // A pattern that reads a column of a table outside it, as in a
        // `LATERAL (FROM GRAPH_TABLE (… WHERE a.id = p.id …))` subquery, where
        // the outer `p` is in scope (URSA-141): refused before DataFusion's
        // physical planner meets the outer reference.
        let plan = keep_paths(plan, &kept)?;
        let plan = match rows {
            Some((rows, tables)) => self.one_row_per(plan, rows, tables, &graph, context)?,
            None => plan,
        };
        let plan = LogicalPlanBuilder::from(plan);
        let plan = match alias {
            Some(_) => plan.build()?,
            None => plan.alias(super::pattern::FUNCTION)?.build()?,
        };
        Ok(RelationPlanning::Planned(Box::new(PlannedRelation::new(
            plan, alias,
        ))))
    }

    /// The table `relation`, which a subquery inside a `GRAPH_TABLE`'s
    /// pattern reads (URSA-34).
    ///
    /// DataFusion looks up the tables a statement names before it plans it,
    /// and the pattern is a string to it, so a table named only there is not
    /// among them. The name is planned as in any query first, so a `WITH`
    /// query in scope is found before a table of its name; only when that
    /// fails is the table looked for in the session's catalogs.
    fn plan_pattern_table(
        &self,
        relation: TableFactor,
        context: &mut dyn RelationPlannerContext,
    ) -> Result<RelationPlanning> {
        let planned = |plan, alias| {
            Ok(RelationPlanning::Planned(Box::new(PlannedRelation::new(
                plan, alias,
            ))))
        };
        let not_named = {
            let _default = InPattern::set(false);
            match context.plan(relation.clone()) {
                Ok(plan) => return planned(plan, None),
                Err(e) => e,
            }
        };
        let TableFactor::Table { name, alias, .. } = relation else {
            return Err(not_named);
        };
        let table = context.object_name_to_table_reference(name)?;
        if context
            .context_provider()
            .get_table_source(table.clone())
            .is_ok()
        {
            return Err(not_named); // it was found: the error is another
        }
        let source = match self.table_source(&table, &*context) {
            Ok(source) => source,
            Err(_) if crate::paths::looks_like_location(table.table()) => {
                return Err(plan(format!(
                    "in GRAPH_TABLE: a subquery inside the pattern cannot open the file '{0}' itself; create a view over it (CREATE VIEW v AS SELECT * FROM '{0}') and read that",
                    table.table()
                )))
            }
            Err(_) => return Err(not_named),
        };
        if let Ok(provider) = source_as_provider(&source) {
            crate::database::check_available(provider.as_ref())?;
        }
        planned(
            LogicalPlanBuilder::scan(table, source, None)?.build()?,
            alias,
        )
    }

    /// A table of `graph`, as a source to plan a scan of.
    fn graph_source(
        &self,
        graph: &PropertyGraph,
        table: &TableReference,
        context: &dyn RelationPlannerContext,
    ) -> Result<Arc<dyn TableSource>> {
        self.read_as(&graph.name, table, context)
    }

    /// The table `table` as the graph called `graph` reads it: a file the
    /// graph opened when it was created, or else the session's table; with
    /// the columns the graph derives from its keys of several columns (see
    /// [`super::composite`]).
    fn read_as(
        &self,
        graph: &str,
        table: &TableReference,
        context: &dyn RelationPlannerContext,
    ) -> Result<Arc<dyn TableSource>> {
        let source = match self.registry.file_table(graph, table) {
            Some(provider) => provider_as_source(provider),
            None => self.table_source(table, context)?,
        };
        match self.registry.get(graph) {
            Some(def) => super::composite::keyed_source(&def, table, source),
            None => Ok(source),
        }
    }

    /// What `pattern`'s conditions and `COLUMNS` read and bind, and the edge
    /// tables whose index is kept between queries (see
    /// [`super::pattern::Usage`]). The default usage (joins only) when the
    /// query reads a column without naming its variable.
    fn analyze(
        &self,
        pattern: &super::pattern::Pattern,
        graph: &PropertyGraph,
        context: &dyn RelationPlannerContext,
    ) -> Result<Analysis> {
        use super::pattern::Element;
        let mut vars = BTreeSet::new();
        let mut written = Vec::new();
        for path in &pattern.paths {
            for element in &path.elements {
                let spec = match element {
                    Element::Node(spec) | Element::Edge(spec, ..) => spec,
                };
                vars.extend(spec.var.clone());
                written.extend(spec.condition.clone());
            }
        }
        written.extend(pattern.condition.clone());
        let paths: BTreeSet<String> = pattern.paths.iter().filter_map(|p| p.var.clone()).collect();
        let normalize = |i: &ast::Ident| context.normalize_ident(i.clone());
        let mut refs = Refs {
            vars: &vars,
            paths: &paths,
            normalize: &normalize,
            depth: 0,
            reads: BTreeMap::new(),
            opaque: false,
            correlated: false,
        };
        let mut analysis = Analysis::default();
        for text in &written {
            let condition = parse_sql_expr(text)?;
            for conjunct in conjuncts(&condition) {
                refs.reads.clear();
                refs.correlated = false;
                let _ = conjunct.visit(&mut refs);
                let read: Vec<String> = refs.reads.keys().cloned().collect();
                for (var, read) in std::mem::take(&mut refs.reads) {
                    merge_read(&mut analysis.usage.reads, var, read);
                }
                if let ([var], false) = (read.as_slice(), refs.correlated) {
                    if let Some(property) = bound_property(conjunct, var, &normalize) {
                        analysis
                            .usage
                            .bound
                            .entry(var.clone())
                            .or_default()
                            .insert(property);
                    }
                    analysis
                        .alone
                        .entry(var.clone())
                        .or_default()
                        .push(conjunct.clone());
                }
            }
        }
        for item in parse_select_items(&pattern.columns)? {
            refs.reads.clear();
            match &item {
                ast::SelectItem::UnnamedExpr(expr)
                | ast::SelectItem::ExprWithAlias { expr, .. } => {
                    let _ = expr.visit(&mut refs);
                }
                ast::SelectItem::QualifiedWildcard(
                    ast::SelectItemQualifiedWildcardKind::ObjectName(name),
                    _,
                ) => {
                    if let Some(var) = name.0.last().and_then(|p| p.as_ident()) {
                        refs.reads.insert(normalize(var), None);
                    }
                }
                _ => refs.opaque = true,
            }
            for (var, read) in std::mem::take(&mut refs.reads) {
                merge_read(&mut analysis.usage.reads, var, read);
            }
        }
        if refs.opaque {
            analysis.usage = super::pattern::Usage::default();
            return Ok(analysis);
        }
        analysis.usage.enabled = true;
        analysis.usage.triangles = analysis.alone.is_empty()
            && crate::options::match_kernels(context.context_provider().options());
        // The edge tables whose index is kept: they and the vertex tables
        // their index is built with read only files.
        for e in &graph.edge_tables {
            let mut tables = vec![&e.table];
            if let (Some(s), Some(d)) = (
                graph.endpoint_vertex(e, true),
                graph.endpoint_vertex(e, false),
            ) {
                tables.push(&s.table);
                tables.push(&d.table);
            }
            let kept = tables.iter().all(|t| {
                self.graph_source(graph, t, context)
                    .is_ok_and(|source| reads_only_files(&source))
            });
            if kept {
                analysis.usage.indexed.insert(e.table.clone());
            }
        }
        Ok(analysis)
    }

    /// The plan of `pattern`'s match on `graph`, as `analysis` lets it be
    /// planned: through the index where it can be, else as joins.
    fn plan_match(
        &self,
        pattern: &super::pattern::Pattern,
        graph: &PropertyGraph,
        analysis: &Analysis,
        context: &mut dyn RelationPlannerContext,
    ) -> Result<LogicalPlan> {
        let combinations = {
            let context: &dyn RelationPlannerContext = context;
            let schema_of = |table: &TableReference| -> Result<Arc<Schema>> {
                Ok(self.graph_source(graph, table, context)?.schema())
            };
            super::pattern::lower(pattern, graph, &schema_of, &analysis.usage)?
        };
        // One plan per combination of element tables, under a UNION ALL
        // (#412); one combination is planned as it always was.
        let mut plans = Vec::new();
        for lowered in &combinations {
            plans.push(self.plan_lowered(pattern, graph, analysis, lowered, None, context)?);
        }
        // Each column says what every combination agrees it is: planned
        // again with those marks, so the UNION's inputs say the same.
        if plans.len() > 1 {
            let marks = common_marks(&plans);
            plans.clear();
            for lowered in &combinations {
                plans.push(self.plan_lowered(
                    pattern,
                    graph,
                    analysis,
                    lowered,
                    Some(&marks),
                    context,
                )?);
            }
        }
        let plan = match plans.len() {
            1 => plans.pop().expect("one plan"),
            _ => union_combinations(plans)?,
        };
        let plan = match_numbers(plan)?;
        // The schema says which pattern was matched.
        let edges = provenance_edges(&combinations);
        let pattern = provenance::pattern_json(&edges);
        let node = SchemaMetadataNode::try_new(
            Arc::new(plan),
            BTreeMap::from([(provenance::PATTERN.to_string(), pattern)]),
        )?;
        Ok(LogicalPlan::Extension(Extension {
            node: Arc::new(node),
        }))
    }

    /// The plan of one combination of element tables of a match. `marks`,
    /// when given, is each column's field metadata, in place of what the
    /// combination alone says (see [`common_marks`]).
    fn plan_lowered(
        &self,
        pattern: &super::pattern::Pattern,
        graph: &PropertyGraph,
        analysis: &Analysis,
        lowered: &super::pattern::Lowered,
        marks: Option<&[BTreeMap<String, String>]>,
        context: &mut dyn RelationPlannerContext,
    ) -> Result<LogicalPlan> {
        use super::path_search::{END, START};
        let source_of = |table: &TableReference, context: &dyn RelationPlannerContext| {
            self.graph_source(graph, table, context)
        };
        // Each condition, and the one variable it reads if it holds a subquery.
        let mut conditions: Vec<(ast::Expr, Option<String>)> = Vec::new();
        for text in &lowered.conditions {
            for conjunct in conjuncts(&parse_sql_expr(text)?) {
                let alone = || analysis.alone.iter().find(|(_, c)| c.contains(conjunct));
                let var = match has_subquery(conjunct) {
                    true => alone().map(|(var, _)| var.clone()),
                    false => None,
                };
                conditions.push((conjunct.clone(), var));
            }
        }
        let mut columns = parse_select_items(&lowered.columns)?;
        // Aggregates over the edges of a quantified edge (`sum(e.amount)`).
        let groups = group_aggregates(&mut columns, pattern, lowered, context)?;
        // Path functions (`path_length(p)`) read their path's relation.
        let paths: Vec<String> = lowered
            .segments
            .iter()
            .filter_map(|s| s.path.clone())
            .collect();
        let mut used: HashMap<String, PathColumns> = HashMap::new();
        // Keys of several columns are given as structs (URSA-143).
        let keys = self.key_structs(graph, lowered, context)?;
        for (condition, _) in &mut conditions {
            key_structs(condition, &keys, context)?;
            super::predicates::rewrite(condition, lowered, graph, context)?;
            path_functions(condition, &paths, &mut used, context)?;
        }
        for (condition, _) in &conditions {
            no_match_number(condition)?;
        }
        for item in &mut columns {
            match_number(item)?;
            // An unnamed path function is named as written: `path_length(p)`.
            if let ast::SelectItem::UnnamedExpr(expr @ ast::Expr::Function(_)) = item {
                let written = expr.to_string();
                let function = written.split('(').next().unwrap_or("").to_lowercase();
                if super::path_search::FUNCTIONS
                    .iter()
                    .any(|(f, _)| *f == function)
                    || matches!(function.as_str(), "same" | "all_different")
                {
                    *item = ast::SelectItem::ExprWithAlias {
                        expr: expr.clone(),
                        alias: ast::Ident::with_quote('"', written),
                    };
                }
            }
            if let ast::SelectItem::UnnamedExpr(expr @ ast::Expr::Function(_)) = item {
                let written = expr.to_string();
                if key_struct_of(expr, &keys, context).is_some() {
                    *item = ast::SelectItem::ExprWithAlias {
                        expr: expr.clone(),
                        alias: ast::Ident::with_quote('"', written),
                    };
                }
            }
            key_structs(item, &keys, context)?;
            super::predicates::rewrite(item, lowered, graph, context)?;
            path_functions(item, &paths, &mut used, context)?;
        }

        // The joined edges whose row numbers are read (`element_id(e)`).
        let mut numbered: BTreeSet<String> = BTreeSet::new();
        {
            let mut read = |expr: &ast::Expr| {
                if let ast::Expr::CompoundIdentifier(parts) = expr {
                    if let [var, column] = parts.as_slice() {
                        if column.value == super::edge_rows::EDGE_ROW {
                            numbered.insert(var.value.clone());
                        }
                    }
                }
                ControlFlow::<()>::Continue(())
            };
            for (condition, _) in &conditions {
                let _ = ast::visit_expressions(condition, &mut read);
            }
            for item in &columns {
                let _ = ast::visit_expressions(item, &mut read);
            }
        }
        let numbered = &numbered;
        // One variable's relation: its element table, aliased by the variable.
        let relation_of = |source: &super::pattern::Source,
                           context: &dyn RelationPlannerContext|
         -> Result<LogicalPlan> {
            let mut table = source_of(&source.table, context)?;
            // A node's rows are its vertex table's: one node each (#411).
            if let Some((name, key)) = &source.vertex {
                if let Ok(provider) = source_as_provider(&table) {
                    table = provider_as_source(super::vertex_keys::unique_keys(
                        &graph.name,
                        name,
                        &source.table,
                        key,
                        provider,
                    ));
                }
            }
            let mut scan = LogicalPlanBuilder::scan(source.table.clone(), table, None)?;
            let row = numbered.contains(&source.var);
            if row {
                let edge = graph
                    .edge_tables
                    .iter()
                    .find(|e| e.table == source.table)
                    .ok_or_else(|| {
                        DataFusionError::Internal(format!(
                            "'{}' has its rows numbered and is not an edge table",
                            source.var
                        ))
                    })?;
                let at = |name: &str| scan.schema().as_arrow().index_of(name);
                let endpoints = (at(&edge.source)?, at(&edge.destination)?);
                let rows =
                    super::edge_rows::EdgeRowsNode::try_new(Arc::new(scan.build()?), endpoints)?;
                scan = LogicalPlanBuilder::from(LogicalPlan::Extension(Extension {
                    node: Arc::new(rows),
                }));
            }
            if let Some(columns) = &source.columns {
                let row =
                    row.then(|| Expr::Column(Column::new_unqualified(super::edge_rows::EDGE_ROW)));
                scan = scan.project(
                    columns
                        .iter()
                        .map(|(column, name)| {
                            Expr::Column(Column::new_unqualified(column)).alias(name)
                        })
                        .chain(row),
                )?;
            }
            // Another of the variable's tables' properties: NULL here (#412).
            if !source.nulls.is_empty() {
                let mut projection: Vec<Expr> = scan
                    .schema()
                    .iter()
                    .map(|(q, f)| Expr::Column(Column::new(q.cloned(), f.name())))
                    .collect();
                for (name, data_type) in &source.nulls {
                    let null = datafusion::common::ScalarValue::try_from(data_type)?;
                    projection.push(Expr::Literal(null, None).alias(name));
                }
                scan = scan.project(projection)?;
            }
            scan.alias(source.var.as_str())?.build()
        };
        // A join column under the name its variable's relation gives it.
        let column = |(var, name): &super::pattern::VarColumn| {
            let source = lowered.sources.iter().find(|s| &s.var == var);
            let name = source
                .and_then(|s| s.columns.as_ref())
                .and_then(|columns| columns.iter().find(|(c, _)| c == name).map(|(_, n)| n))
                .unwrap_or(name);
            Expr::Column(Column::new(Some(var.as_str()), name))
        };
        let source = |var: &str| {
            lowered
                .sources
                .iter()
                .find(|s| s.var == var)
                .expect("a node has a source")
        };
        // A node's key column's type, and its property names.
        let key_of = |key: &super::pattern::VarColumn,
                      context: &dyn RelationPlannerContext|
         -> Result<(DataType, Vec<String>)> {
            let s = source(&key.0);
            let schema = source_of(&s.table, context)?.schema();
            let key_type = schema.field_with_name(&key.1)?.data_type().clone();
            let names = match &s.columns {
                None => vec![key.1.clone()],
                Some(columns) => columns
                    .iter()
                    .filter(|(c, _)| c == &key.1)
                    .map(|(_, n)| n.clone())
                    .collect(),
            };
            Ok((key_type, names))
        };
        // The distinct keys a node can have, as one column `START`: the
        // values its conditions name, if they do (with `named_only`, only
        // then), else its table's keys; either way, those the conditions on
        // it alone keep.
        let node_keys = |key: &super::pattern::VarColumn,
                         named_only: bool,
                         context: &mut dyn RelationPlannerContext|
         -> Result<Option<LogicalPlan>> {
            let var = key.0.as_str();
            let alone = analysis.alone.get(var).map(Vec::as_slice).unwrap_or(&[]);
            let (key_type, names) = key_of(key, &*context)?;
            let named = named_keys(var, &key_type, &names, alone, context)?;
            let (relation, skip) = match named {
                Some((relation, skip)) => (relation, skip),
                None if named_only => return Ok(None),
                None => (relation_of(source(var), &*context)?, None),
            };
            let mut keep = Vec::new();
            for (i, conjunct) in alone.iter().enumerate() {
                if Some(i) == skip {
                    continue;
                }
                if let Ok(expr) = context.sql_to_expr(conjunct.clone(), relation.schema()) {
                    keep.push(expr);
                }
            }
            let mut keys = LogicalPlanBuilder::from(relation);
            if let Some(predicate) = keep.into_iter().reduce(Expr::and) {
                keys = keys.filter(predicate)?;
            }
            Ok(Some(
                keys.project(vec![column(key).alias(START)])?
                    .distinct()?
                    .build()?,
            ))
        };

        // The relations: every joined variable's, then every segment's.
        let mut relations: Vec<(&str, LogicalPlan)> = Vec::new();
        let on_index = |var: &str| lowered.segments.iter().any(|s| s.var == var);
        let joins_edges = lowered.triangle.is_none()
            && lowered.branches[0]
                .iter()
                .any(|join| matches!(join, super::pattern::Join::Equal((a, _), _) if !on_index(a)));
        // Whether a node's conditions are to be on its relation: unless a
        // search ran on them already, or the match is all searches, whose
        // joins [`super::pattern_fuse`] knows without them.
        let filters_first = |var: &str| {
            let node = super::pattern::Starts::Node;
            let mut ends = lowered
                .segments
                .iter()
                .filter(|s| s.start == var || s.end == var)
                .peekable();
            (ends.peek().is_none() || joins_edges)
                && !ends.any(|s| {
                    (s.start == var && s.starts == node)
                        || (s.end == var && s.targets == Some(node))
                })
        };
        // The variables whose conditions are on their relations already.
        let mut filtered: BTreeSet<&str> = BTreeSet::new();
        for source in lowered.sources.iter().filter(|s| s.joined) {
            let var = source.var.as_str();
            let mut relation = LogicalPlanBuilder::from(relation_of(source, context)?);
            // A condition with a subquery becomes a semi join, which the
            // optimizer leaves above the joins: here it is below them.
            if filters_first(var) {
                let mut kept = Vec::new();
                for (condition, of) in std::mem::take(&mut conditions) {
                    let on_it = (of.as_deref() == Some(var))
                        .then(|| context.sql_to_expr(condition.clone(), relation.schema()));
                    match on_it {
                        Some(Ok(predicate)) => {
                            relation = relation.filter(predicate)?;
                            filtered.insert(var);
                        }
                        _ => kept.push((condition, of)),
                    }
                }
                conditions = kept;
            }
            relations.push((var, relation.build()?));
        }
        let mut searches: Vec<LogicalPlan> = Vec::new();
        for segment in &lowered.segments {
            // The keys an earlier segment reached.
            let after = |segment: usize, end: bool| -> Result<LogicalPlan> {
                let column = if end { END } else { START };
                LogicalPlanBuilder::from(searches[segment].clone())
                    .project(vec![Expr::Column(Column::new(
                        Some(lowered.segments[segment].var.as_str()),
                        column,
                    ))
                    .alias(START)])?
                    .distinct()?
                    .build()
            };
            let starts = match segment.starts {
                super::pattern::Starts::Node => node_keys(&segment.start_key, false, context)?
                    .expect("a node's keys, named or not"),
                super::pattern::Starts::After { segment, end } => after(segment, end)?,
            };
            let targets = match segment.targets {
                None => None,
                Some(super::pattern::Starts::Node) => node_keys(&segment.end_key, true, context)?,
                Some(super::pattern::Starts::After { segment, end }) => Some(after(segment, end)?),
            };
            let table = source_of(&segment.edges, context)?;
            let edge_column =
                |name: &str| Expr::Column(Column::new(Some(segment.edges.clone()), name));
            let (source, destination) = (
                edge_column(&segment.source),
                edge_column(&segment.destination),
            );
            let edges = LogicalPlanBuilder::scan(segment.edges.clone(), table, None)?
                .project(vec![source.clone(), destination.clone()])?
                .build()?;
            // The nodes the search runs over: the keys of the vertex tables
            // the edges connect, as an algorithm's (#311). An edge table with
            // an end that refers to no vertex table has its endpoints as nodes.
            let element = graph.edge_tables.iter().find(|e| {
                e.table == segment.edges
                    && e.source == segment.source
                    && e.destination == segment.destination
            });
            let ends = element.map(|e| {
                (
                    graph.endpoint_vertex(e, true),
                    graph.endpoint_vertex(e, false),
                )
            });
            let vertices = match ends {
                Some((Some(s), Some(d))) => {
                    let id_type = endpoint_id_type(&graph.name, &edges, &source, &destination)?;
                    let tables = if s.name == d.name {
                        vec![s]
                    } else {
                        vec![s, d]
                    };
                    let source_of = |t: &TableReference| source_of(t, &*context);
                    keys_plan(&tables, &id_type, &source_of)?.map(Arc::new)
                }
                _ => None,
            };
            let filter = segment
                .condition
                .as_ref()
                .map(|condition| {
                    let table = source_of(&segment.edges, context)?;
                    let scan = LogicalPlanBuilder::scan(segment.edges.clone(), table, None)?;
                    edge_filter(pattern, graph, lowered, segment, condition, scan, context)
                })
                .transpose()?;
            let read = segment
                .path
                .as_ref()
                .and_then(|p| used.get(p).copied())
                .unwrap_or_default();
            if read.cost && segment.selector != super::pattern::Selector::Cheapest {
                let path = segment.path.as_deref().unwrap_or("p");
                return Err(plan(format!(
                    "in GRAPH_TABLE: path_cost({path}) is what the edges of a cheapest path cost together, as MATCH {path} = ANY CHEAPEST (a)-[e COST e.weight]->*(b); of another path, add up a property of its edges, as sum(e.weight)"
                )));
            }
            let node = PathSearchNode::try_new(
                graph.name.clone(),
                Search {
                    direction: segment.direction,
                    quantifier: segment.quantifier,
                    selector: segment.selector,
                    mode: segment.mode,
                },
                PathColumns {
                    edges: groups.iter().any(|g| g.segment == segment.var),
                    ..PathColumns::default()
                }
                .with(read),
                Arc::new(edges),
                vertices,
                Arc::new(starts),
                targets.map(Arc::new),
                segment.known_only,
                source,
                destination,
            )?
            .with_filter(filter);
            searches.push(
                LogicalPlanBuilder::from(LogicalPlan::Extension(Extension {
                    node: Arc::new(node),
                }))
                .alias(segment.var.as_str())?
                .build()?,
            );
        }
        let segments = lowered.segments.iter().map(|s| s.var.as_str());
        relations.extend(segments.zip(searches));
        if let Some(triangle) = &lowered.triangle {
            let source_of = |t: &TableReference| source_of(t, &*context);
            let relation = super::triangles::relation(graph, triangle, &source_of)?;
            relations.push((triangle.var.as_str(), relation));
        }
        let bound = |var: &str| analysis.usage.bound.contains_key(var);
        let first = |var: &str| filtered.contains(var) || bound(var);
        let mut from: Option<LogicalPlanBuilder> = None;
        for relation in in_join_order(relations, lowered, &first) {
            from = Some(match from {
                None => LogicalPlanBuilder::from(relation),
                Some(b) => b.cross_join(relation)?,
            });
        }
        let joined = from.expect("a pattern has a node").build()?;
        let mut base = LogicalPlanBuilder::from(joined.clone());
        // A node that is not joined has its key under its own name: the
        // segment (or triangle) column it is, cast back to the key's type.
        let mut named: Vec<Expr> = Vec::new();
        let mut keys: HashMap<Column, Expr> = HashMap::new();
        if !lowered.aliases.is_empty() {
            named = base
                .schema()
                .iter()
                .map(|(q, f)| Expr::Column(Column::new(q.cloned(), f.name())))
                .collect();
            for alias in &lowered.aliases {
                let segment = lowered.segments.iter().find(|s| s.var == alias.column.0);
                let corners = lowered.triangle.iter().flat_map(|t| &t.nodes);
                let key = match segment {
                    Some(segment) if segment.start == alias.var => &segment.start_key,
                    Some(segment) => &segment.end_key,
                    None => corners
                        .filter(|(var, _)| *var == alias.var)
                        .map(|(_, key)| key)
                        .next()
                        .expect("an alias names a segment or a triangle's node"),
                };
                let (key_type, names) = key_of(key, context)?;
                let value = Expr::Column(Column::new(
                    Some(alias.column.0.as_str()),
                    alias.column.1.as_str(),
                ));
                let value = if value.get_type(base.schema())? == key_type {
                    value
                } else {
                    cast(value, key_type)
                };
                for name in names {
                    let relation = Some(alias.var.as_str());
                    keys.insert(Column::new(relation, &name), value.clone());
                    named.push(value.clone().alias_qualified(relation, name));
                }
            }
            base = base.project(named.clone())?;
        }
        let base = base.build()?;
        let explain = |e: DataFusionError| explain_field_error(e, pattern, &base);
        let mut branches = Vec::new();
        for joins in &lowered.branches {
            // DataFusion finds the joins of a filter only right above the
            // relations, and plans cross joins otherwise. So they are below
            // the names of the nodes that are not joined, and apart from the
            // conditions with subqueries, whose semi joins would come between.
            let mut filter: Vec<Expr> = joins
                .iter()
                .map(|join| match join {
                    super::pattern::Join::Equal(a, b) => column(a).eq(column(b)),
                    super::pattern::Join::NotEqual(a, b) => column(a).not_eq(column(b)),
                })
                .collect();
            let mut subqueries: Vec<Expr> = Vec::new();
            for (condition, _) in &conditions {
                let subquery = has_subquery(condition);
                let condition = context
                    .sql_to_expr(condition.clone(), base.schema())
                    .map_err(explain)?;
                match subquery {
                    true => subqueries.push(condition),
                    false => filter.push(with_values(condition, &keys)?),
                }
            }
            let mut branch = LogicalPlanBuilder::from(joined.clone());
            if let Some(predicate) = filter.into_iter().reduce(Expr::and) {
                branch = branch.filter(predicate)?;
            }
            if !named.is_empty() {
                branch = branch.project(named.clone())?;
            }
            if let Some(predicate) = subqueries.into_iter().reduce(Expr::and) {
                branch = branch.filter(predicate)?;
            }
            if !groups.is_empty() {
                branch = self.with_group_aggregates(branch, &groups, graph, lowered, context)?;
            }
            let schema = branch.schema().clone();
            let mut projection = Vec::new();
            for item in &columns {
                match item {
                    ast::SelectItem::UnnamedExpr(expr) => projection.push(
                        context
                            .sql_to_expr(expr.clone(), &schema)
                            .map_err(explain)?,
                    ),
                    ast::SelectItem::ExprWithAlias { expr, alias } => projection.push(
                        context
                            .sql_to_expr(expr.clone(), &schema)
                            .map_err(explain)?
                            .alias(context.normalize_ident(alias.clone())),
                    ),
                    ast::SelectItem::QualifiedWildcard(
                        ast::SelectItemQualifiedWildcardKind::ObjectName(name),
                        _,
                    ) => {
                        let var = context.normalize_ident(
                            name.0
                                .last()
                                .and_then(|p| p.as_ident().cloned())
                                .unwrap_or_else(|| ast::Ident::new(name.to_string())),
                        );
                        let of_var = |(q, _): &(Option<&TableReference>, &Arc<Field>)| {
                            q.is_some_and(|q| q.table() == var)
                        };
                        // An edge's row number is not one of its properties.
                        let of_var = |(q, f): &(Option<&TableReference>, &Arc<Field>)| {
                            of_var(&(*q, *f))
                                && f.name() != super::edge_rows::EDGE_ROW
                                && !super::composite::is_derived(f.name())
                        };
                        let columns: Vec<Expr> = match lowered.shared.get(&var) {
                            // A variable over several tables: the properties
                            // they all have, in one order (#412).
                            Some(shared) => {
                                if shared.is_empty() {
                                    return Err(plan(format!(
                                        "in GRAPH_TABLE: {var}.* returns the properties every table '{var}' can be a row of has, and its tables have none in common; list what to return, as COLUMNS (element_id({var})), or give '{var}' a label (#412)"
                                    )));
                                }
                                shared
                                    .iter()
                                    .filter_map(|name| {
                                        schema
                                            .iter()
                                            .find(|(q, f)| of_var(&(*q, *f)) && f.name() == name)
                                    })
                                    .map(|(q, f)| Expr::Column(Column::new(q.cloned(), f.name())))
                                    .collect()
                            }
                            None => schema
                                .iter()
                                .filter(|(q, f)| of_var(&(*q, *f)))
                                .map(|(q, f)| Expr::Column(Column::new(q.cloned(), f.name())))
                                .collect(),
                        };
                        if columns.is_empty() {
                            if let Some(refusal) = several_edges(pattern, &var) {
                                return Err(refusal);
                            }
                            return Err(plan(format!(
                                "in GRAPH_TABLE: COLUMNS ({var}.*) names no variable '{var}'"
                            )));
                        }
                        projection.extend(columns);
                    }
                    other => {
                        return Err(plan(format!(
                        "in GRAPH_TABLE: COLUMNS takes expressions, as a.name AS name; got {other}"
                    )))
                    }
                }
            }
            // An aggregate would aggregate over the match's rows (#414).
            let aggregate = |e: &Expr| {
                datafusion::common::tree_node::TreeNode::exists(e, |e| {
                    Ok(matches!(e, Expr::AggregateFunction(_)))
                })
                .unwrap_or(false)
            };
            if projection.iter().any(aggregate) {
                return Err(plan(
                    "in GRAPH_TABLE: aggregates in COLUMNS need a quantified edge variable, as sum(e.amount) for -[e]->{1,3}: they are over the edges of a path. To aggregate over the matches, aggregate outside: SELECT count(*) FROM GRAPH_TABLE (…)"
                        .to_string(),
                ));
            }
            // Each column says what it is (`provenance`): a variable's key,
            // a property, a path's nodes. A computed column says nothing.
            let projection = projection.into_iter().enumerate().map(|(i, expr)| {
                let column = match &expr {
                    Expr::Alias(alias) => alias.expr.as_ref(),
                    other => other,
                };
                let metadata = match (marks, column) {
                    (Some(marks), _) => marks.get(i).filter(|m| !m.is_empty()).cloned(),
                    (
                        None,
                        Expr::Column(Column {
                            relation: Some(TableReference::Bare { table }),
                            name,
                            ..
                        }),
                    ) => lowered.provenance(&graph.name, table, name),
                    (None, _) => None,
                };
                match metadata {
                    Some(metadata) => provenance::marked(expr, metadata),
                    None => expr,
                }
            });
            branches.push(branch.project(projection)?.build()?);
        }
        // The joins of an undirected edge are a UNION ALL, which names
        // repeated columns `id_1`; a match whose undirected edges are all
        // expanded keeps those names.
        if branches.len() == 1 && lowered.union {
            let branch = branches.pop().expect("one branch");
            branches.push(renamed_repeats(branch)?);
        }
        let mut branches = branches.into_iter();
        let mut plan = LogicalPlanBuilder::from(branches.next().expect("one branch at least"));
        for branch in branches {
            plan = plan.union(branch)?;
        }
        plan.build()
    }

    /// `branch`, a pattern's match, with each aggregate of `groups` as a
    /// column: the aggregate over the edges of that row's path.
    ///
    /// Per searched edge with aggregates: the distinct `edges` lists of the
    /// match's rows are unnested, joined to the edge table by the edges' row
    /// numbers, and aggregated by the list they came from; the result is
    /// joined back on the list. An aggregate depends on the path's edges
    /// alone, so rows with the same edges share one. A path of no edges has
    /// no row there, so its aggregates are NULL (a `count` is then 0: see
    /// [`group_aggregates`]).
    fn with_group_aggregates(
        &self,
        branch: LogicalPlanBuilder,
        groups: &[GroupAggregate],
        graph: &PropertyGraph,
        lowered: &super::pattern::Lowered,
        context: &mut dyn RelationPlannerContext,
    ) -> Result<LogicalPlanBuilder> {
        use super::edge_rows::EDGE_ROW;
        use datafusion::logical_expr::JoinType;
        const PATH: &str = "__ursa_group_path";
        const EDGE: &str = "__ursa_group_edge";
        let matched = branch.build()?;
        let mut out = LogicalPlanBuilder::from(matched.clone());
        let mut segments: Vec<&str> = groups.iter().map(|g| g.segment.as_str()).collect();
        segments.dedup();
        for name in segments {
            let segment = lowered
                .segments
                .iter()
                .find(|s| s.var == name)
                .expect("an aggregate's segment");
            // The edge table's rows, numbered as the paths' edges are, under
            // the edge variable's name.
            let edges = self.edge_rows(
                graph,
                &segment.edges,
                (&segment.source, &segment.destination),
                &segment.properties,
                &segment.edge,
                context,
            )?;
            let list = Expr::Column(Column::new(Some(name), super::path_search::EDGES));
            let path = || Expr::Column(Column::from_name(PATH));
            let steps = LogicalPlanBuilder::from(matched.clone())
                .project(vec![list.clone().alias(PATH)])?
                .distinct()?
                .project(vec![path(), path().alias(EDGE)])?
                .unnest_column(EDGE)?;
            let joined = steps.join(
                edges,
                JoinType::Inner,
                (
                    vec![Column::from_name(EDGE)],
                    vec![Column::new(Some(segment.edge.as_str()), EDGE_ROW)],
                ),
                None,
            )?;
            let key = format!("{PATH}_{name}");
            let mut aggregates = Vec::new();
            let mut columns = vec![path().alias(&key)];
            for group in groups.iter().filter(|g| g.segment == name) {
                let aggregate = context.sql_to_expr(group.call.clone(), joined.schema())?;
                aggregates.push(aggregate.alias(&group.name));
                columns.push(Expr::Column(Column::from_name(&group.name)));
            }
            let aggregated = joined
                .aggregate(vec![path()], aggregates)?
                .project(columns)?
                .alias(GROUPS)?
                .build()?;
            out = out.join_on(
                aggregated,
                JoinType::Left,
                vec![list.eq(Expr::Column(Column::new(Some(GROUPS), key)))],
            )?;
        }
        Ok(out)
    }

    /// The rows of `table`, an edge table whose endpoints are the columns
    /// `source` and `destination`, numbered as a path's `edges` number them
    /// ([`super::edge_rows`]), under the name `var`: its `properties` (as
    /// [`super::pattern::Source::columns`] lists them; `None` is every
    /// column) and its row number.
    #[allow(clippy::too_many_arguments)]
    fn edge_rows(
        &self,
        graph: &PropertyGraph,
        table: &TableReference,
        (source, destination): (&str, &str),
        properties: &Option<Vec<(String, String)>>,
        var: &str,
        context: &dyn RelationPlannerContext,
    ) -> Result<LogicalPlan> {
        use super::edge_rows::{EdgeRowsNode, EDGE_ROW};
        let scan = LogicalPlanBuilder::scan(
            table.clone(),
            self.graph_source(graph, table, context)?,
            None,
        )?
        .build()?;
        let at = |column: &str| scan.schema().as_arrow().index_of(column);
        let endpoints = (at(source)?, at(destination)?);
        let rows = LogicalPlanBuilder::from(LogicalPlan::Extension(Extension {
            node: Arc::new(EdgeRowsNode::try_new(Arc::new(scan), endpoints)?),
        }));
        let unqualified = |name: &str| Expr::Column(Column::new_unqualified(name));
        let columns: Vec<Expr> = match properties {
            None => rows
                .schema()
                .fields()
                .iter()
                .filter(|f| !super::composite::is_derived(f.name()))
                .map(|f| unqualified(f.name()))
                .collect(),
            Some(properties) => properties
                .iter()
                .map(|(column, name)| unqualified(column).alias(name))
                .chain([unqualified(EDGE_ROW)])
                .collect(),
        };
        rows.project(columns)?.alias(var)?.build()
    }

    /// The vertex table, and for `ONE ROW PER STEP` the edge table, that the
    /// vertices and edges of `per`'s path are rows of (element names): the
    /// clause's variables have one table's properties each.
    fn tables_of_rows(
        &self,
        per: &PathRows,
        graph: &PropertyGraph,
        context: &dyn RelationPlannerContext,
    ) -> Result<(Option<String>, Option<String>)> {
        let clause = per.rows.clause();
        let step = per.rows.step();
        // The one vertex table and the one edge table of the path.
        let (vertices, edges) = {
            let context: &dyn RelationPlannerContext = context;
            let schema_of = |table: &TableReference| -> Result<Arc<Schema>> {
                Ok(self.graph_source(graph, table, context)?.schema())
            };
            let combinations = super::pattern::lower(
                &per.probe,
                graph,
                &schema_of,
                &super::pattern::Usage::default(),
            )?;
            let mut vertices: BTreeSet<Option<String>> = BTreeSet::new();
            let mut edges: BTreeSet<String> = BTreeSet::new();
            for variable in combinations.iter().flat_map(|c| &c.variables) {
                match &variable.kind {
                    super::pattern::VariableKind::Node { label, .. }
                        if per.nodes.contains(&variable.var) =>
                    {
                        vertices.insert(label.clone());
                    }
                    super::pattern::VariableKind::Edge { label }
                        if per.edges.contains(&variable.var) =>
                    {
                        edges.insert(label.clone());
                    }
                    _ => {}
                }
            }
            (vertices, edges)
        };
        let one = |tables: Vec<String>, what: &str, var: &str, list: &str| {
            match tables.as_slice()
        {
            [table] => Ok(table.clone()),
            _ => Err(plan(format!(
                "in GRAPH_TABLE: {clause} needs a path whose {what} are rows of one table, so that '{var}' has one set of properties; here they are rows of {}. Return {list}(p) in COLUMNS instead, and unnest it",
                tables.iter().map(|t| graph.spelled(t)).collect::<Vec<_>>().join(", ")
            ))),
        }
        };
        // A graph without vertex tables has its nodes' keys alone.
        let vertex = match vertices.iter().all(Option::is_none) {
            true => None,
            false => Some(one(
                vertices
                    .into_iter()
                    .map(|v| v.unwrap_or_else(|| "no vertex table".to_string()))
                    .collect(),
                "vertices",
                &per.rows.vars[0],
                "vertices",
            )?),
        };
        let edge = match step {
            true => Some(one(
                edges.into_iter().collect(),
                "edges",
                &per.rows.vars[1],
                "edges",
            )?),
            false => None,
        };
        Ok((vertex, edge))
    }

    /// The match `matched` of a pattern with `ONE ROW PER VERTEX` or `ONE ROW
    /// PER STEP`, as that clause's rows (URSA-34): what [`rows_of_a_path`]
    /// left to do.
    ///
    /// Each match is repeated once per vertex, or per step, of its path, by
    /// unnesting the numbers 1 to that count. The clause's variables are
    /// relations of their names, joined to the row by what the path's lists
    /// hold at that number: a vertex by its key, an edge by its row in the
    /// edge table. A path of no edges has one step, of its vertex alone; the
    /// joins are left joins, so that step's edge and second vertex are NULL.
    /// `COLUMNS` is then read from the match's hidden columns and the
    /// variables' relations.
    fn one_row_per(
        &self,
        matched: LogicalPlan,
        per: PathRows,
        (vertex, edge): (Option<String>, Option<String>),
        graph: &PropertyGraph,
        context: &mut dyn RelationPlannerContext,
    ) -> Result<LogicalPlan> {
        use datafusion::logical_expr::JoinType;
        let clause = per.rows.clause();
        let step = per.rows.step();
        // The result says which pattern was matched, as the match does.
        let pattern = matched
            .schema()
            .metadata()
            .get(provenance::PATTERN)
            .cloned();
        let key = |slot: usize| format!("{ROWS}key_{slot}");
        let id = |slot: usize| format!("{ROWS}id_{slot}");
        let quoted = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
        let all = |plan: &LogicalPlanBuilder| -> Vec<Expr> {
            plan.schema()
                .iter()
                .map(|(q, f)| Expr::Column(Column::new(q.cloned(), f.name())))
                .collect()
        };
        // One row per vertex, or per step: a path of no edges has one step.
        let mut out = LogicalPlanBuilder::from(matched);
        let count = match step {
            true => {
                format!("greatest(coalesce(CAST(array_length(\"{ROWS}edges\") AS BIGINT), 0), 1)")
            }
            false => format!("coalesce(CAST(array_length(\"{ROWS}vertices\") AS BIGINT), 0)"),
        };
        let numbers = context
            .sql_to_expr(
                parse_sql_expr(&format!("range(1, {count} + 1)"))?,
                out.schema(),
            )?
            .alias(format!("{ROWS}step"));
        let mut columns = all(&out);
        columns.push(numbers);
        out = out.project(columns)?.unnest_column(format!("{ROWS}step"))?;
        let mut keys = vec![format!("array_element(\"{ROWS}vertices\", \"{ROWS}step\")")];
        if step {
            keys.push(format!("array_element(\"{ROWS}edges\", \"{ROWS}step\")"));
            keys.push(format!(
                "array_element(\"{ROWS}vertices\", \"{ROWS}step\" + 1)"
            ));
        }
        let mut columns = all(&out);
        for (slot, sql) in keys.iter().enumerate() {
            columns.push(
                context
                    .sql_to_expr(parse_sql_expr(sql)?, out.schema())?
                    .alias(key(slot)),
            );
        }
        out = out.project(columns)?;
        for (slot, var) in per.rows.vars.iter().enumerate() {
            // A variable is joined when a column reads it: its key and its
            // place in the path are the step's own.
            if !per.read[slot] {
                continue;
            }
            let (relation, on) = match slot {
                1 => {
                    let table = graph
                        .edge_tables
                        .iter()
                        .find(|e| Some(&e.name) == edge.as_ref())
                        .expect("a variable's edge table");
                    let properties = {
                        let context: &dyn RelationPlannerContext = context;
                        let schema_of = |table: &TableReference| -> Result<Arc<Schema>> {
                            Ok(self.graph_source(graph, table, context)?.schema())
                        };
                        super::pattern::properties(&table.table, &table.labels(), &[], &schema_of)?
                    };
                    let relation = self.edge_rows(
                        graph,
                        &table.table,
                        (&table.source, &table.destination),
                        &properties,
                        var,
                        context,
                    )?;
                    (relation, super::edge_rows::EDGE_ROW.to_string())
                }
                _ => {
                    // The vertex table's rows, as a pattern of one node has
                    // them: its properties, and its key as paths give it.
                    let node = super::pattern::Pattern {
                        graph: graph.name.clone(),
                        paths: vec![super::pattern::PathPattern {
                            var: None,
                            selector: super::pattern::Selector::All,
                            mode: super::pattern::Mode::Walk,
                            elements: vec![super::pattern::Element::Node(super::pattern::Spec {
                                var: Some(var.clone()),
                                labels: vertex.iter().cloned().collect(),
                                condition: None,
                                cost: None,
                            })],
                        }],
                        condition: None,
                        columns: format!(
                            "{v}.*, element_id({v}) AS {}",
                            quoted(&id(slot)),
                            v = quoted(var)
                        ),
                        rows: None,
                    };
                    let analysis = self.analyze(&node, graph, context)?;
                    let relation = self.plan_match(&node, graph, &analysis, context)?;
                    let relation = LogicalPlanBuilder::from(relation)
                        .alias(var.as_str())?
                        .build()?;
                    (relation, id(slot))
                }
            };
            let on = Expr::Column(Column::from_name(key(slot)))
                .eq(Expr::Column(Column::new(Some(var.as_str()), on)));
            out = out.join_on(relation, JoinType::Left, vec![on])?;
        }
        // COLUMNS, over the match's hidden columns and the variables' rows.
        let schema = out.schema().clone();
        let mut projection = Vec::new();
        for item in &per.columns {
            match item {
                ast::SelectItem::UnnamedExpr(expr) => {
                    projection.push(context.sql_to_expr(expr.clone(), &schema)?)
                }
                ast::SelectItem::ExprWithAlias { expr, alias } => projection.push(
                    context
                        .sql_to_expr(expr.clone(), &schema)?
                        .alias(context.normalize_ident(alias.clone())),
                ),
                ast::SelectItem::QualifiedWildcard(
                    ast::SelectItemQualifiedWildcardKind::ObjectName(name),
                    _,
                ) => {
                    let var = context.normalize_ident(
                        name.0
                            .last()
                            .and_then(|p| p.as_ident().cloned())
                            .unwrap_or_else(|| ast::Ident::new(name.to_string())),
                    );
                    let before = projection.len();
                    projection.extend(
                        schema
                            .iter()
                            .filter(|(q, f)| {
                                q.is_some_and(|q| q.table() == var)
                                    && !f.name().starts_with("__ursa_")
                            })
                            .map(|(q, f)| Expr::Column(Column::new(q.cloned(), f.name()))),
                    );
                    if projection.len() == before {
                        return Err(plan(format!(
                            "in GRAPH_TABLE: COLUMNS ({var}.*) has no property to return with {clause}; list what to return, as COLUMNS ({var}.id)"
                        )));
                    }
                }
                other => {
                    return Err(plan(format!(
                        "in GRAPH_TABLE: COLUMNS takes expressions, as a.name AS name; got {other}"
                    )))
                }
            }
        }
        let aggregate = |e: &Expr| {
            TreeNode::exists(e, |e| Ok(matches!(e, Expr::AggregateFunction(_)))).unwrap_or(false)
        };
        if projection.iter().any(aggregate) {
            return Err(plan(format!(
                "in GRAPH_TABLE: an aggregate in COLUMNS is over the edges of a path, as sum(e.amount) for -[e]->{{1,3}}, and not over a variable of {clause}, which is one vertex or edge in each row. To aggregate over the rows, aggregate outside: SELECT count(*) FROM GRAPH_TABLE (…)"
            )));
        }
        let rows = out.project(projection)?.build()?;
        match pattern {
            Some(pattern) => Ok(LogicalPlan::Extension(Extension {
                node: Arc::new(SchemaMetadataNode::try_new(
                    Arc::new(rows),
                    BTreeMap::from([(provenance::PATTERN.to_string(), pattern)]),
                )?),
            })),
            None => Ok(rows),
        }
    }

    fn first_argument_is_a_graph(
        &self,
        args: &TableFunctionArgs,
        context: &dyn RelationPlannerContext,
    ) -> bool {
        // A bare name only: a string is a file to read_csv('flights') and
        // its siblings, whatever graphs there are.
        match args.args.first() {
            Some(FunctionArg::Unnamed(FunctionArgExpr::Expr(ast::Expr::Identifier(ident)))) => self
                .registry
                .get(&context.normalize_ident(ident.clone()))
                .is_some(),
            _ => false,
        }
    }

    /// The graph a call names first (the pair it runs on), and the arguments
    /// after it. As in DuckPGQ, `f(g, vertex_table, edge_table)` names the pair
    /// in a graph with several element tables; with one edge table, `f(g)`
    /// implies it (#295). For a function of two-mode graphs whose edge table
    /// goes between two vertex tables, those two as well (URSA-243).
    fn graph_argument(
        &self,
        target: Target,
        args: TableFunctionArgs,
        context: &dyn RelationPlannerContext,
    ) -> Result<(Arc<GraphDef>, Option<TwoTables>, Vec<FunctionArg>)> {
        let name = target.name();
        let mut args = args.args.into_iter();
        let missing = || {
            plan(format!(
                "{name}() needs a graph as its first argument: {}",
                target.signature()
            ))
        };
        let graph = match args.next() {
            None => return Err(missing()),
            Some(arg) if name_argument(&arg).is_some() => {
                let ident = name_argument(&arg).expect("matched by the guard");
                self.graph(&context.normalize_ident(ident))?
            }
            Some(FunctionArg::Unnamed(FunctionArgExpr::Expr(ast::Expr::Function(_))))
                if matches!(target, Target::Algorithms) =>
            {
                return Err(missing())
            }
            Some(FunctionArg::Unnamed(other)) => {
                return Err(plan(format!(
                    "the first argument of {name}() must be the name of a graph; got {other}"
                )))
            }
            Some(_) => return Err(missing()),
        };
        // DuckPGQ's positional (vertex table, edge table), bare or quoted
        // (`pagerank('g', 'Person', 'Knows')`, as DuckPGQ's docs write them).
        // In algorithms(), whose other arguments are calls, a name is taken as
        // one only if the graph has an element table by that name, so a call
        // written without parentheses (`algorithms(g, degree)`) keeps its own
        // error.
        let mut args = args.peekable();
        let mut labels = Vec::new();
        while let Some(ident) = args.peek().and_then(name_argument) {
            let label = context.normalize_ident(ident);
            if matches!(target, Target::Algorithms)
                && graph.vertex_table(&label).is_none()
                && graph.edge_table(&label).is_none()
            {
                break;
            }
            args.next();
            labels.push(label);
        }
        let rest: Vec<FunctionArg> = args.collect();
        // The pair is positional, as in DuckPGQ; a name for it is not read.
        if labels.is_empty() && !matches!(target, Target::Algorithms) {
            let pair_name = rest.iter().find_map(|arg| match arg {
                FunctionArg::Named { name, .. } => {
                    let name = context.normalize_ident(name.clone());
                    PAIR_NAMES.contains(&name.as_str()).then_some(name)
                }
                _ => None,
            });
            if let Some(param) = pair_name {
                return Err(plan(format!(
                    "{name}() takes the vertex table and the edge table by position, right \
                     after the graph, not as '{param} =>': write {name}({}, <vertex table>, \
                     <edge table>), then any named parameters",
                    graph.name
                )));
            }
        }
        let (vertex, edge) = match labels.as_slice() {
            [] => (None, None),
            [vertex, edge] => (Some(vertex.as_str()), Some(edge.as_str())),
            _ => {
                return Err(plan(format!(
                    "{name}() takes a graph, optionally followed by a vertex table and an edge \
                     table ({name}({}, <vertex table>, <edge table>)), then named parameters; \
                     got {} name{} after the graph",
                    graph.name,
                    labels.len(),
                    if labels.len() == 1 { "" } else { "s" }
                )))
            }
        };
        if traversal::TWO_MODE.contains(&name) {
            if let Some(tables) = graph.two_tables(vertex, edge)? {
                return Ok((Arc::new(tables.def.clone()), Some(tables), named_args(rest)));
            }
        }
        let pair = graph.pair(vertex, edge)?;
        Ok((Arc::new(pair), None, named_args(rest)))
    }

    /// The graph called `name`.
    fn graph(&self, name: &str) -> Result<Arc<PropertyGraph>> {
        if let Some(graph) = self.registry.get(name) {
            return Ok(graph);
        }
        if let Some(why) = self.registry.unavailable(name) {
            return Err(plan(why));
        }
        let names = self.registry.names();
        let hint = match did_you_mean(name, names.iter().map(String::as_str)) {
            Some(s) => format!("; did you mean '{s}'?"),
            None if names.is_empty() => {
                "; no graphs are defined (define one with CREATE PROPERTY GRAPH)".to_string()
            }
            None => format!(". The graphs are: {}", names.join(", ")),
        };
        Err(plan(format!("graph '{name}' does not exist{hint}")))
    }
}

/// The relations of a match in an order to join them in: each after one it
/// has a join key with, where there is one, so that the edges are followed
/// from the nodes the query names. DataFusion joins them as they come, but for
/// the side of each join that is built. `first` says which variables' relations
/// the query limits.
fn in_join_order<'a>(
    mut relations: Vec<(&'a str, LogicalPlan)>,
    lowered: &super::pattern::Lowered,
    first: &dyn Fn(&str) -> bool,
) -> Vec<LogicalPlan> {
    // Each branch joins the same relations, along an edge or against it.
    let joins = lowered.branches.first().map(Vec::as_slice).unwrap_or(&[]);
    let edges = |s: &super::pattern::Segment| (s.edges.clone(), s.source.clone());
    let one_index = lowered
        .segments
        .windows(2)
        .all(|w| edges(&w[0]) == edges(&w[1]));
    let mut joined: BTreeSet<&str> = BTreeSet::new();
    let mut out = Vec::with_capacity(relations.len());
    while !relations.is_empty() {
        let connected = relations.iter().position(|(var, _)| {
            joins.iter().any(|join| match join {
                super::pattern::Join::Equal((a, _), (b, _)) => {
                    (a == var && joined.contains(b.as_str()))
                        || (b == var && joined.contains(a.as_str()))
                }
                super::pattern::Join::NotEqual(..) => false,
            })
        });
        // Else the start of the match, or of a part no join connects to the
        // rest: where a search from named nodes starts, a node the query
        // limits, or where any search starts.
        //
        // [`super::pattern_fuse`] makes one operator of searches on one index
        // when the first node's table comes before the search that reaches it.
        let place = |of: &str| relations.iter().position(|(var, _)| *var == of);
        let search = |named: bool| {
            let searches = lowered.segments.iter();
            searches
                .filter(|s| !named || first(&s.start))
                .find_map(|s| {
                    let end = one_index.then(|| place(&s.end)).flatten();
                    place(&s.start).or(end).or_else(|| place(&s.var))
                })
        };
        let next = connected
            .or_else(|| search(true))
            .or_else(|| relations.iter().position(|(var, _)| first(var)))
            .or_else(|| search(false))
            .unwrap_or(0);
        let (var, relation) = relations.remove(next);
        joined.insert(var);
        out.push(relation);
    }
    out
}

/// Whether `expr` holds a subquery.
fn has_subquery(expr: &ast::Expr) -> bool {
    struct Subquery;
    impl ast::Visitor for Subquery {
        type Break = ();
        fn pre_visit_query(&mut self, _query: &ast::Query) -> ControlFlow<()> {
            ControlFlow::Break(())
        }
    }
    expr.visit(&mut Subquery).is_break()
}

/// `expr` with the value of each column `values` has in its place.
fn with_values(expr: Expr, values: &HashMap<Column, Expr>) -> Result<Expr> {
    expr.transform_up(|e| {
        let value = match &e {
            Expr::Column(column) => values.get(column).cloned(),
            _ => None,
        };
        Ok(match value {
            Some(value) => Transformed::yes(value),
            None => Transformed::no(e),
        })
    })
    .data()
}

/// The parts of `expr` joined by `AND`.
fn conjuncts(expr: &ast::Expr) -> Vec<&ast::Expr> {
    match expr {
        ast::Expr::BinaryOp {
            left,
            op: ast::BinaryOperator::And,
            right,
        } => {
            let mut parts = conjuncts(left);
            parts.extend(conjuncts(right));
            parts
        }
        ast::Expr::Nested(inner) => conjuncts(inner),
        other => vec![other],
    }
}

/// The variable of `expr` and the struct its ids are given as, when `expr`
/// is `element_id(a)` of a node or `vertices(p)` of a path whose keys have
/// several columns (`keys`: a NULL of the struct, by variable).
fn key_struct_of<'a>(
    expr: &ast::Expr,
    keys: &'a HashMap<String, ast::Expr>,
    context: &dyn RelationPlannerContext,
) -> Option<&'a ast::Expr> {
    let ast::Expr::Function(f) = expr else {
        return None;
    };
    let [name] = f.name.0.as_slice() else {
        return None;
    };
    let function = name.as_ident()?.value.to_lowercase();
    if !matches!(function.as_str(), "element_id" | "vertices") {
        return None;
    }
    let FunctionArguments::List(list) = &f.args else {
        return None;
    };
    let [FunctionArg::Unnamed(FunctionArgExpr::Expr(ast::Expr::Identifier(var)))] =
        list.args.as_slice()
    else {
        return None;
    };
    keys.get(&context.normalize_ident(var.clone()))
}

/// Wrap each `element_id(a)` and `vertices(p)` in `node` whose ids are keys
/// of several columns, so that it gives them as structs: the call is left
/// inside for the rewrites after this one.
fn key_structs<V: VisitMut>(
    node: &mut V,
    keys: &HashMap<String, ast::Expr>,
    context: &dyn RelationPlannerContext,
) -> Result<()> {
    if keys.is_empty() {
        return Ok(());
    }
    let _ = visit_expressions_mut(node, |expr: &mut ast::Expr| {
        if let Some(like) = key_struct_of(expr, keys, context) {
            let call = format!("{}(NULL, NULL)", super::composite::DECODE);
            if let Ok(ast::Expr::Function(mut f)) = parse_sql_expr(&call) {
                if let FunctionArguments::List(list) = &mut f.args {
                    list.args = vec![
                        FunctionArg::Unnamed(FunctionArgExpr::Expr(expr.clone())),
                        FunctionArg::Unnamed(FunctionArgExpr::Expr(like.clone())),
                    ];
                }
                *expr = ast::Expr::Function(f);
            }
        }
        ControlFlow::<()>::Continue(())
    });
    Ok(())
}

/// Rewrite each path function in `node` (`path_length(p)`, `vertices(p)`,
/// `edges(p)`, `element_id(p)`) to the column of `p`'s relation it reads,
/// and note in `used` which columns each path needs.
fn path_functions<V: VisitMut>(
    node: &mut V,
    paths: &[String],
    used: &mut HashMap<String, PathColumns>,
    context: &dyn RelationPlannerContext,
) -> Result<()> {
    let flow = visit_expressions_mut(node, |expr: &mut ast::Expr| {
        let ast::Expr::Function(f) = expr else {
            return ControlFlow::Continue(());
        };
        let [name] = f.name.0.as_slice() else {
            return ControlFlow::Continue(());
        };
        let Some(name) = name.as_ident() else {
            return ControlFlow::Continue(());
        };
        let function = name.value.to_lowercase();
        let Some((_, column)) = super::path_search::FUNCTIONS
            .iter()
            .find(|(f, _)| *f == function)
        else {
            return ControlFlow::Continue(());
        };
        let arg = match &f.args {
            FunctionArguments::List(list) => match list.args.as_slice() {
                [FunctionArg::Unnamed(FunctionArgExpr::Expr(ast::Expr::Identifier(i)))] => {
                    Some(context.normalize_ident(i.clone()))
                }
                _ => None,
            },
            _ => None,
        };
        let Some(path) = arg.filter(|a| paths.contains(a)) else {
            return ControlFlow::Break(plan(format!(
                "in GRAPH_TABLE: {function}() takes a path variable, as {function}(p) for MATCH p = (a)-[e]->*(b){}",
                if paths.is_empty() {
                    String::new()
                } else {
                    format!("; the paths are {}", paths.join(", "))
                }
            )));
        };
        let needs = used.entry(path.clone()).or_default();
        match *column {
            super::path_search::VERTICES => needs.vertices = true,
            super::path_search::EDGES => needs.edges = true,
            super::path_search::ELEMENTS => needs.elements = true,
            super::path_search::COST => needs.cost = true,
            _ => {}
        }
        *expr = ast::Expr::CompoundIdentifier(vec![
            ast::Ident::with_quote('"', path),
            ast::Ident::with_quote('"', *column),
        ]);
        ControlFlow::Continue(())
    });
    match flow {
        ControlFlow::Break(e) => Err(e),
        ControlFlow::Continue(()) => Ok(()),
    }
}

/// An aggregate over the edges of a quantified edge, `sum(e.amount)` in
/// `-[e]->{1,3}`: a group variable's aggregate (URSA-34).
#[derive(Debug, Clone, PartialEq)]
struct GroupAggregate {
    /// The searched edge's relation ([`super::pattern::Segment::var`]).
    segment: String,
    /// The column it is computed as.
    name: String,
    /// The aggregate, as written.
    call: ast::Expr,
}

/// The relation the aggregates of [`GroupAggregate`]s are columns of.
const GROUPS: &str = "__ursa_groups";

/// Replace each aggregate over the edges of a quantified edge in `items`
/// with the column it is computed as, and return them.
///
/// An aggregate is one over a quantified edge when it reads that edge's
/// properties, and then it reads nothing else: `sum(e.amount)`, `max(e.at)`,
/// `count(e.id)`, `array_agg(e.kind)`. Any aggregate function works; each is
/// over the edges of one path, in no order. A `count` of a path of no edges
/// is 0, and any other aggregate of one is NULL.
fn group_aggregates(
    items: &mut [ast::SelectItem],
    pattern: &super::pattern::Pattern,
    lowered: &super::pattern::Lowered,
    context: &dyn RelationPlannerContext,
) -> Result<Vec<GroupAggregate>> {
    use super::pattern::Element;
    let quantified: BTreeSet<&str> = pattern
        .paths
        .iter()
        .flat_map(|p| &p.elements)
        .filter_map(|element| match element {
            Element::Edge(spec, _, Some(_)) => spec.var.as_deref(),
            _ => None,
        })
        .collect();
    let mut groups: Vec<GroupAggregate> = Vec::new();
    if quantified.is_empty() {
        return Ok(groups);
    }
    for item in items.iter_mut() {
        // An unnamed aggregate is named as written: `sum(e.amount)`.
        if let ast::SelectItem::UnnamedExpr(expr @ ast::Expr::Function(_)) = item {
            *item = ast::SelectItem::ExprWithAlias {
                expr: expr.clone(),
                alias: ast::Ident::with_quote('"', expr.to_string()),
            };
        }
        let flow = visit_expressions_mut(item, |expr: &mut ast::Expr| {
            let ast::Expr::Function(f) = expr else {
                return ControlFlow::Continue(());
            };
            let [name] = f.name.0.as_slice() else {
                return ControlFlow::Continue(());
            };
            let Some(function) = name.as_ident().map(|i| i.value.to_lowercase()) else {
                return ControlFlow::Continue(());
            };
            if f.over.is_some()
                || context
                    .context_provider()
                    .get_aggregate_meta(&function)
                    .is_none()
            {
                return ControlFlow::Continue(());
            }
            // The variables the aggregate reads.
            let mut read: BTreeSet<String> = BTreeSet::new();
            let _ = ast::visit_expressions(&f.args, |e: &ast::Expr| {
                if let ast::Expr::CompoundIdentifier(parts) = e {
                    if let Some(var) = parts.first() {
                        read.insert(context.normalize_ident(var.clone()));
                    }
                }
                ControlFlow::<()>::Continue(())
            });
            let Some(edge) = read.iter().find(|v| quantified.contains(v.as_str())) else {
                return ControlFlow::Continue(());
            };
            if read.len() > 1 {
                return ControlFlow::Break(plan(format!(
                    "in GRAPH_TABLE: {expr} is an aggregate over the edges of '{edge}', so it can read only {edge}'s properties; it also reads {}",
                    read.iter()
                        .filter(|v| *v != edge)
                        .map(|v| format!("'{v}'"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
            let Some(segment) = lowered
                .segments
                .iter()
                .find(|s| &s.edge == edge && !s.fixed)
            else {
                return ControlFlow::Continue(());
            };
            let name = format!("g{}", groups.len());
            let column = ast::Expr::CompoundIdentifier(vec![
                ast::Ident::with_quote('"', GROUPS),
                ast::Ident::with_quote('"', &name),
            ]);
            let call = std::mem::replace(expr, column);
            if function == "count" {
                let sql = format!("coalesce({expr}, 0)");
                match parse_sql_expr(&sql) {
                    Ok(counted) => *expr = counted,
                    Err(e) => return ControlFlow::Break(e),
                }
            }
            groups.push(GroupAggregate {
                segment: segment.var.clone(),
                name,
                call,
            });
            ControlFlow::Continue(())
        });
        if let ControlFlow::Break(e) = flow {
            return Err(e);
        }
    }
    // By segment, so that each segment's aggregates are computed together.
    groups.sort_by(|a, b| a.segment.cmp(&b.segment));
    Ok(groups)
}

/// What a selector keeps of a path of several edges (see
/// [`paths_of_several_edges`]): per pair of the path's first and last nodes,
/// its `k` shortest matches, or every one as short as the shortest.
#[derive(Debug, Clone, PartialEq)]
struct KeptPath {
    /// `ANY SHORTEST`, `ANY`, `ANY k`, `SHORTEST k`; `None` is `ALL SHORTEST`.
    k: Option<u32>,
}

/// The columns a kept path adds to the pattern's `COLUMNS`, for
/// [`keep_paths`] to read and drop: `__ursa_keep_<i>_<what>`.
const KEPT: &str = "__ursa_keep_";

fn kept_column(i: usize, what: &str) -> String {
    format!("{KEPT}{i}_{what}")
}

/// `pattern` with each path of several edges that is searched (it has a
/// quantified edge beside others, and a path variable or a selector; or a
/// selector over single edges) written as paths the planner has: one of its
/// own for each quantified edge, searched between the two nodes at its ends,
/// and the single edges between them joined (URSA-34).
///
/// `p = ANY SHORTEST (a)-[k]->*(b)-[s]->(c)` is then `ANY SHORTEST
/// (a)-[k]->*(b), (b)-[s]->(c)`: the shortest path from `a` to each `b`, and
/// the edges from there. A shortest path from `a` to `c` is among those rows,
/// since the part of it up to its `b` is a shortest path to that `b`; so the
/// selector keeps, per `a` and `c`, the shortest of the rows (a [`KeptPath`],
/// applied by [`keep_paths`] to the planned match). The same holds for the
/// `k` shortest and for `ALL SHORTEST`. It does not hold for a path mode:
/// the shortest trail to `c` may leave a longer way to `b`, so a mode with a
/// selector over several edges stays refused.
///
/// A mode without a selector (`p = TRAIL (a)-[k]->*(b)-[s]->(c)`) is of each
/// part and of the whole: a trail's parts are trails, so each searched part
/// has the mode, and the rows whose parts repeat an edge or a node between
/// them are then left out by a condition on the whole path's lists. The ids
/// of two tables are not compared: edges are compared within their edge
/// table, so each needs one, and nodes in a graph of one vertex table.
///
/// The path's functions are read from its parts: `path_length(p)` is the sum
/// of the parts' lengths, `vertices(p)` and `edges(p)` are their lists, one
/// after another.
fn paths_of_several_edges(
    mut pattern: super::pattern::Pattern,
    graph: &dyn Fn() -> Result<Arc<PropertyGraph>>,
    context: &dyn RelationPlannerContext,
) -> Result<(super::pattern::Pattern, Vec<KeptPath>)> {
    use super::pattern::{Element, Mode, PathPattern, Selector, Spec, PATH_ELEMENT};
    let split = |path: &PathPattern| {
        let edges = path
            .elements
            .iter()
            .filter(|e| matches!(e, Element::Edge(..)));
        let quantified = edges
            .clone()
            .any(|e| matches!(e, Element::Edge(_, _, Some(_))));
        edges.count() > 1
            && match path.mode {
                Mode::Walk => path.selector != Selector::All || (path.var.is_some() && quantified),
                _ => path.selector == Selector::All,
            }
    };
    if !pattern.paths.iter().any(split) {
        return Ok((pattern, Vec::new()));
    }
    let quoted = |v: &str| format!("\"{}\"", v.replace('"', "\"\""));
    let id = |v: &str| format!("element_id({})", quoted(v));
    let mut unnamed = 0;
    let mut kept: Vec<KeptPath> = Vec::new();
    // Per path variable: its length, its vertices and its edges, as SQL.
    let mut functions: BTreeMap<String, [String; 3]> = BTreeMap::new();
    // The variables inside a kept path, and the path's own name: a condition
    // after the pattern may not read them (see below).
    let mut inside: BTreeMap<String, String> = BTreeMap::new();
    let mut columns: Vec<String> = Vec::new();
    // What each path's mode asks of the whole path.
    let mut modes: Vec<String> = Vec::new();
    let paths = std::mem::take(&mut pattern.paths);
    let alone = paths.len() == 1;
    for mut path in paths {
        if !split(&path) {
            pattern.paths.push(path);
            continue;
        }
        let shown = match path.selector {
            Selector::All => "a path variable",
            Selector::AllShortest => "ALL SHORTEST",
            Selector::Shortest(_) => "ANY SHORTEST",
            Selector::Cheapest => {
                return Err(plan(
                    "in GRAPH_TABLE: ANY CHEAPEST takes a path that is one repeated edge between two nodes for now, as ANY CHEAPEST (a)-[e COST e.weight]->*(b); match the rest in another path of the MATCH".to_string(),
                ))
            }
        };
        if path.selector != Selector::All && !alone {
            return Err(plan(format!(
                "in GRAPH_TABLE: {shown} over a path of several edges must be the only path of the MATCH for now; a selector on a path that is one edge between two nodes, as ANY SHORTEST (a)-[e]->*(b), can stand beside other paths"
            )));
        }
        let mut name = |spec: &mut Spec| {
            spec.var
                .get_or_insert_with(|| {
                    unnamed += 1;
                    format!("{PATH_ELEMENT}s{unnamed}")
                })
                .clone()
        };
        let named: Vec<bool> = path
            .elements
            .iter()
            .map(|e| match e {
                Element::Node(spec) | Element::Edge(spec, ..) => spec.var.is_some(),
            })
            .collect();
        // The path's parts: the fixed edges so far, and each searched edge.
        let mut run: Vec<Element> = Vec::new();
        let mut parts: Vec<PathPattern> = Vec::new();
        let joined = |run: Vec<Element>| PathPattern {
            var: None,
            selector: Selector::All,
            mode: Mode::Walk,
            elements: run,
        };
        let mut fixed = 0usize;
        let (mut lengths, mut vertices, mut edges) = (Vec::new(), Vec::new(), Vec::new());
        // The edges' lists again, each with its edge table: a trail's edges
        // are compared within one.
        let mut edges_by_table: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let graph = match path.mode {
            Mode::Walk => None,
            _ => Some(graph()?),
        };
        // The vertex tables of the path's nodes, as its edges say: `None`
        // where an edge can be of several tables, or does not say.
        let mut node_tables: BTreeSet<Option<String>> = BTreeSet::new();
        // A searched part of a simple path may not close: only the whole may.
        let part_mode = match path.mode {
            Mode::Simple => Mode::Acyclic,
            mode => mode,
        };
        let mut names: Vec<String> = Vec::new();
        let mut elements = std::mem::take(&mut path.elements).into_iter();
        let Some(Element::Node(mut first)) = elements.next() else {
            unreachable!("a path starts with a node")
        };
        let start = name(&mut first);
        names.push(start.clone());
        vertices.push(format!("make_array({})", id(&start)));
        run.push(Element::Node(first));
        let mut end = start.clone();
        while let (
            Some(Element::Edge(mut edge, direction, quantifier)),
            Some(Element::Node(mut node)),
        ) = (elements.next(), elements.next())
        {
            if let (Mode::Simple | Mode::Acyclic, Some(graph)) = (path.mode, &graph) {
                let any = edge.labels.is_empty()
                    || edge.labels.iter().any(|l| l == super::pattern::ANY_LABEL);
                let mut tables = graph
                    .edge_tables
                    .iter()
                    .filter(|e| any || edge.labels.iter().any(|l| e.answers_to(l)));
                let ends = match (tables.next(), tables.next()) {
                    (Some(table), None) => [true, false]
                        .map(|source| graph.endpoint_vertex(table, source).map(|v| &v.name)),
                    _ => [None, None],
                };
                for end in ends {
                    node_tables.insert(end.cloned());
                }
            }
            if let (Mode::Trail, Some(graph)) = (path.mode, &graph) {
                let any = edge.labels.is_empty()
                    || edge.labels.iter().any(|l| l == super::pattern::ANY_LABEL);
                let tables: Vec<&super::EdgeTable> = graph
                    .edge_tables
                    .iter()
                    .filter(|e| any || edge.labels.iter().any(|l| e.answers_to(l)))
                    .collect();
                match tables.as_slice() {
                    [table] => {
                        let list = match quantifier {
                            None => format!("make_array({})", id(&name(&mut edge))),
                            Some(_) => String::new(),
                        };
                        edges_by_table
                            .entry(table.name.clone())
                            .or_default()
                            .push(list);
                    }
                    _ => {
                        return Err(plan(format!(
                            "in GRAPH_TABLE: TRAIL over a path of several edges needs each edge to be of one edge table, and one of them can be of {}; give it one label",
                            match tables.len() {
                                0 => "none".to_string(),
                                _ => tables
                                    .iter()
                                    .map(|e| graph.spelled(&e.name))
                                    .collect::<Vec<_>>()
                                    .join(", "),
                            }
                        )))
                    }
                }
            }
            let edge_name = name(&mut edge);
            let node_name = name(&mut node);
            names.push(edge_name.clone());
            names.push(node_name.clone());
            let again = Element::Node(Spec {
                var: Some(node_name.clone()),
                ..Spec::default()
            });
            match quantifier {
                None => {
                    fixed += 1;
                    edges.push(format!("make_array({})", id(&edge_name)));
                    vertices.push(format!("make_array({})", id(&node_name)));
                    run.push(Element::Edge(edge, direction, None));
                    run.push(Element::Node(node));
                }
                Some(_) => {
                    let part = name(&mut Spec::default());
                    // The node before it: written here if no fixed edge has it.
                    let before = match run.len() {
                        1 => run.pop().expect("one"),
                        _ => {
                            parts.push(joined(std::mem::take(&mut run)));
                            Element::Node(Spec {
                                var: Some(end.clone()),
                                ..Spec::default()
                            })
                        }
                    };
                    lengths.push(format!("path_length({})", quoted(&part)));
                    edges.push(format!("edges({})", quoted(&part)));
                    for lists in edges_by_table.values_mut() {
                        if let Some(list) = lists.iter_mut().find(|l| l.is_empty()) {
                            *list = format!("edges({})", quoted(&part));
                        }
                    }
                    vertices.push(format!(
                        "array_slice(vertices({p}), 2, path_length({p}) + 1)",
                        p = quoted(&part)
                    ));
                    parts.push(PathPattern {
                        var: Some(part),
                        selector: path.selector,
                        mode: part_mode,
                        elements: vec![
                            before,
                            Element::Edge(edge, direction, quantifier),
                            Element::Node(node),
                        ],
                    });
                    run.push(again);
                }
            }
            end = node_name;
        }
        if run.len() > 1 {
            parts.push(joined(run));
        }
        pattern.paths.extend(parts);

        lengths.insert(0, format!("CAST({fixed} AS BIGINT)"));
        let length = format!("({})", lengths.join(" + "));
        let list = |parts: &[String]| match parts {
            [one] => one.clone(),
            _ => format!("array_concat({})", parts.join(", ")),
        };
        let (vertices, edges) = (list(&vertices), list(&edges));
        // No two alike in a list.
        let distinct = |list: &str| {
            format!(
                "coalesce(array_length(array_distinct({list})), 0) = coalesce(array_length({list}), 0)"
            )
        };
        match (path.mode, &graph) {
            (Mode::Walk, _) | (_, None) => {}
            (Mode::Trail, _) => modes.extend(
                edges_by_table
                    .values()
                    .filter(|lists| lists.len() > 1)
                    .map(|lists| distinct(&list(lists))),
            ),
            (mode, Some(graph)) => {
                let one_table = node_tables.len() == 1 && !node_tables.contains(&None);
                if graph.vertex_tables.len() > 1 && !one_table {
                    return Err(plan(format!(
                        "in GRAPH_TABLE: {} over a path of several edges needs its nodes to be of one vertex table for now: give each edge the label of an edge table within one vertex table. TRAIL takes edges between any",
                        match mode {
                            Mode::Simple => "SIMPLE",
                            _ => "ACYCLIC",
                        }
                    )));
                }
                match mode {
                    Mode::Acyclic => modes.push(distinct(&vertices)),
                    // The first may be the last, and nowhere else.
                    _ => {
                        let length = format!("CAST(array_length({vertices}) AS BIGINT)");
                        let rest = format!("array_slice({vertices}, 2, {length})");
                        let inside = format!("array_slice({vertices}, 2, {length} - 1)");
                        modes.push(format!(
                            "({} AND NOT coalesce(array_has({inside}, array_element({vertices}, 1)), false))",
                            distinct(&rest)
                        ));
                    }
                }
            }
        }
        if path.selector != Selector::All {
            let i = kept.len();
            for (what, sql) in [
                ("start", id(&start)),
                ("end", id(&end)),
                ("length", length.clone()),
                ("edges", edges.clone()),
            ] {
                columns.push(format!("{sql} AS {}", quoted(&kept_column(i, what))));
            }
            kept.push(KeptPath {
                k: match path.selector {
                    Selector::Shortest(k) => Some(k),
                    _ => None,
                },
            });
            let last = names.len() - 1;
            for (at, var) in names.iter().enumerate() {
                if at != 0 && at != last && named[at] {
                    inside.insert(var.clone(), shown.to_string());
                }
            }
            if let Some(var) = &path.var {
                inside.insert(var.clone(), shown.to_string());
            }
        }
        if let Some(var) = path.var {
            if names.contains(&var) || functions.contains_key(&var) {
                return Err(plan(format!(
                    "in GRAPH_TABLE: '{var}' names a path and another variable; give the path its own name"
                )));
            }
            functions.insert(var, [length, vertices, edges]);
        }
    }

    // A condition after the pattern is read of the paths the selector kept.
    // One on the path's two ends, or on another path, is as well read first,
    // and the search then starts from the nodes it names; one on a node or
    // an edge inside the path, or on the path itself, is not.
    if let Some(condition) = &pattern.condition {
        let expr = parse_sql_expr(condition)?;
        let mut read: Option<String> = None;
        let _ = ast::visit_expressions(&expr, |e: &ast::Expr| {
            let ident = match e {
                ast::Expr::Identifier(i) => Some(i),
                ast::Expr::CompoundIdentifier(parts) => parts.first(),
                _ => None,
            };
            if let Some(var) = ident.map(|i| context.normalize_ident(i.clone())) {
                if inside.contains_key(&var) {
                    read = Some(var);
                    return ControlFlow::Break(());
                }
            }
            ControlFlow::Continue(())
        });
        if let Some(var) = read {
            return Err(plan(format!(
                "in GRAPH_TABLE: the condition after the pattern reads '{var}', inside a path of several edges with {}, which is not supported yet: it would be read of the paths kept. A condition in the element, as (b WHERE …), is read before they are chosen; one on the path's first and last nodes can stay where it is",
                inside[&var]
            )));
        }
    }

    let mut items = parse_select_items(&pattern.columns)?;
    for item in &mut items {
        // An unnamed path function is named as written: `path_length(p)`.
        if let ast::SelectItem::UnnamedExpr(expr @ ast::Expr::Function(_)) = item {
            if path_function(expr, context).is_some_and(|(_, p)| functions.contains_key(&p)) {
                *item = ast::SelectItem::ExprWithAlias {
                    expr: expr.clone(),
                    alias: ast::Ident::with_quote('"', expr.to_string()),
                };
            }
        }
        several_edge_path_functions(item, &functions, context)?;
    }
    let mut items: Vec<String> = items.iter().map(|item| item.to_string()).collect();
    items.extend(columns);
    pattern.columns = items.join(", ");
    let mut conditions: Vec<&mut String> = pattern.condition.iter_mut().collect();
    for path in &mut pattern.paths {
        for element in &mut path.elements {
            let (Element::Node(spec) | Element::Edge(spec, ..)) = element;
            conditions.extend(spec.condition.iter_mut());
        }
    }
    for condition in conditions {
        let mut expr = parse_sql_expr(condition)?;
        several_edge_path_functions(&mut expr, &functions, context)?;
        *condition = expr.to_string();
    }
    if !modes.is_empty() {
        modes.extend(pattern.condition.take().map(|c| format!("({c})")));
        pattern.condition = Some(modes.join(" AND "));
    }
    Ok((pattern, kept))
}

/// Rewrite each path function of a path in `functions` (its length, its
/// vertices and its edges, as SQL) in `node`: see [`paths_of_several_edges`].
fn several_edge_path_functions<V: VisitMut>(
    node: &mut V,
    functions: &BTreeMap<String, [String; 3]>,
    context: &dyn RelationPlannerContext,
) -> Result<()> {
    let flow = visit_expressions_mut(node, |expr: &mut ast::Expr| {
        let Some((function, path)) = path_function(expr, context) else {
            return ControlFlow::Continue(());
        };
        let Some([length, vertices, edges]) = functions.get(&path) else {
            return ControlFlow::Continue(());
        };
        let sql = match function {
            "path_length" => length,
            "vertices" => vertices,
            "edges" => edges,
            "path_cost" => {
                return ControlFlow::Break(plan(format!(
                    "in GRAPH_TABLE: path_cost({path}) is what the edges of a cheapest path cost together, and a cheapest path is one repeated edge between two nodes, as MATCH {path} = ANY CHEAPEST (a)-[e COST e.weight]->*(b)"
                )))
            }
            _ => {
                return ControlFlow::Break(plan(format!(
                    "in GRAPH_TABLE: element_id({path}) of a path of several edges is not supported yet; use vertices({path}) and edges({path})"
                )))
            }
        };
        match parse_sql_expr(sql) {
            Ok(new) => {
                *expr = new;
                ControlFlow::Continue(())
            }
            Err(e) => ControlFlow::Break(e),
        }
    });
    match flow {
        ControlFlow::Break(e) => Err(e),
        ControlFlow::Continue(()) => Ok(()),
    }
}

/// `plan`, the match of a pattern [`paths_of_several_edges`] rewrote, with
/// only the rows each selector keeps, and without the columns it read.
fn keep_paths(plan: LogicalPlan, kept: &[KeptPath]) -> Result<LogicalPlan> {
    use datafusion::functions_window::expr_fn::{rank, row_number};
    use datafusion::logical_expr::ExprFunctionExt;
    if kept.is_empty() {
        return Ok(plan);
    }
    let shown: Vec<Expr> = plan
        .schema()
        .iter()
        .filter(|(_, field)| !field.name().starts_with(KEPT))
        .map(|(qualifier, field)| Expr::Column(Column::new(qualifier.cloned(), field.name())))
        .collect();
    let mut plan = LogicalPlanBuilder::from(plan);
    for (i, path) in kept.iter().enumerate() {
        let read = |what: &str| Expr::Column(Column::from_name(kept_column(i, what)));
        let pair = vec![read("start"), read("end")];
        let place = kept_column(i, "place");
        let (window, most) = match path.k {
            // The first by its edges among paths as short: any, but the same
            // one each time.
            Some(k) => (
                row_number()
                    .partition_by(pair)
                    .order_by(vec![
                        read("length").sort(true, false),
                        read("edges").sort(true, false),
                    ])
                    .build()?,
                k,
            ),
            None => (
                rank()
                    .partition_by(pair)
                    .order_by(vec![read("length").sort(true, false)])
                    .build()?,
                1,
            ),
        };
        plan = plan.window(vec![window.alias(&place)])?.filter(
            Expr::Column(Column::from_name(&place))
                .lt_eq(datafusion::logical_expr::lit(u64::from(most))),
        )?;
    }
    plan.project(shown)?.build()
}

thread_local! {
    /// The tables a plan in the making reads that no catalog has: the
    /// unions [`edges_of_several_tables`] searches, by name.
    static UNIONS: std::cell::RefCell<HashMap<String, Arc<dyn TableSource>>> =
        std::cell::RefCell::new(HashMap::new());
}

/// The names [`edges_of_several_tables`] gave its unions, forgotten when the
/// pattern is planned: their scans hold the views by then.
#[derive(Default)]
struct Unions(Vec<String>);

impl Drop for Unions {
    fn drop(&mut self) {
        UNIONS.with(|unions| {
            for name in &self.0 {
                unions.borrow_mut().remove(name);
            }
        });
    }
}

/// The next union's number.
static UNION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl GraphFunctions {
    /// `pattern` with each searched edge that can be a row of several edge
    /// tables (`-[:knows|follows]->+`) searched over those tables together,
    /// and the graph to match it on: `graph` with the tables that search
    /// reads (URSA-225).
    ///
    /// A path search runs on one edge table's index, so the edge tables are
    /// read as one: a view that is their `UNION ALL`. Its two ends can then
    /// be rows of different vertex tables, whose keys may be equal (tag 1 and
    /// class 1), so the view names each endpoint by its table and its key
    /// (`'0:1'`, `'1:1'`), and its nodes are another view, the union of
    /// those vertex tables' keys named the same way. The edge becomes a path
    /// of its own between two nodes of that view, each equal by a condition
    /// to the node written at that end:
    ///
    /// ```text
    /// (t:tag)-[:has_type|subclass_of]->+(c:tagclass)
    /// (t:tag), (c:tagclass), (s:nodes)-[:edges]->+(d:nodes)
    ///     WHERE s.id = '0:' || t.id AND d.id = '1:' || c.id
    /// ```
    ///
    /// A search starts from the nodes its first node's own conditions keep,
    /// so `s` is given `t`'s: `s.id IN (the ids of the pattern (t:tag WHERE
    /// …))`; `d` likewise, for the search's targets.
    ///
    /// The path's length is the search's. What names its nodes and edges
    /// (`vertices(p)`, `edges(p)`, the edge's properties) is refused for now:
    /// they are the views' rows, not the tables'.
    fn edges_of_several_tables(
        &self,
        mut pattern: super::pattern::Pattern,
        graph: Arc<PropertyGraph>,
        context: &mut dyn RelationPlannerContext,
    ) -> Result<(super::pattern::Pattern, Arc<PropertyGraph>, Unions)> {
        use super::pattern::{Element, Mode, PathPattern, Selector, Spec, ANY_LABEL, PATH_ELEMENT};
        use datafusion::logical_expr::{binary_expr, lit, Operator};
        let mut unions = Unions::default();
        // The edge tables an edge's labels name.
        let tables_of = |spec: &Spec| -> Vec<&super::EdgeTable> {
            let any = spec.labels.is_empty() || spec.labels.iter().any(|l| l == ANY_LABEL);
            graph
                .edge_tables
                .iter()
                .filter(|e| any || spec.labels.iter().any(|l| e.answers_to(l)))
                .collect()
        };
        // An edge table that joins two vertex tables: an edge of it that
        // repeats, or goes either way, is searched as several tables are, its
        // nodes named by their tables.
        let between_two = |edge: &super::EdgeTable| match (
            graph.endpoint_vertex(edge, true),
            graph.endpoint_vertex(edge, false),
        ) {
            (Some(source), Some(destination)) => source.name != destination.name,
            _ => false,
        };
        let searched = |path: &PathPattern, element: &Element| match element {
            Element::Edge(spec, direction, quantifier) => match tables_of(spec).as_slice() {
                [] => false,
                [edge] => quantifier.is_some_and(|q| {
                    between_two(edge)
                        && (q != super::pattern::Quantifier::ONCE
                            || *direction == super::pattern::Direction::Any)
                }),
                _ => {
                    quantifier.is_some()
                        || path.selector != Selector::All
                        || path.mode != Mode::Walk
                }
            },
            Element::Node(_) => false,
        };
        if !pattern
            .paths
            .iter()
            .any(|p| p.elements.iter().any(|e| searched(p, e)))
        {
            return Ok((pattern, graph, unions));
        }
        let quoted = |v: &str| format!("\"{}\"", v.replace('"', "\"\""));
        let text = |s: &str| format!("'{}'", s.replace('\'', "''"));
        let mut extended = (*graph).clone();
        // An end that refers to its one vertex table by default says so, now
        // that the graph gets more.
        for edge in &mut extended.edge_tables {
            for source in [true, false] {
                let vertex = graph.endpoint_vertex(edge, source).map(|v| v.name.clone());
                match source {
                    true => edge.source_vertex = vertex,
                    false => edge.destination_vertex = vertex,
                }
            }
        }
        // A node's key, named by its table: `'<table's number>:<key>'`.
        let tag = |v: &VertexTable| {
            let at = graph
                .vertex_tables
                .iter()
                .position(|t| t.name == v.name)
                .expect("a vertex table of the graph");
            format!("{at}:")
        };
        let tagged = |tag: String, column: Expr| {
            binary_expr(
                lit(tag),
                Operator::StringConcat,
                cast(column, DataType::Utf8),
            )
        };
        // The same of a node variable, as SQL in the pattern.
        let tagged_sql = |var: &str, vertices: &[&VertexTable]| {
            let cases: Vec<String> = vertices
                .iter()
                .map(|v| {
                    format!(
                        "WHEN {}({}, {}) THEN {}",
                        super::pattern::IS_LABELED,
                        quoted(var),
                        text(&v.name),
                        text(&tag(v))
                    )
                })
                .collect();
            format!(
                "(CASE {} END || CAST(element_id({}) AS VARCHAR))",
                cases.join(" "),
                quoted(var)
            )
        };
        let mut conditions: Vec<String> = Vec::new();
        // The edge and path variables that are now a union's, and the edge
        // tables of each.
        let mut edges: BTreeMap<String, String> = BTreeMap::new();
        let mut union_paths: BTreeMap<String, String> = BTreeMap::new();
        // A union made: its nodes' table, its edges' label, its vertex
        // tables and their keys' type.
        type Made = (String, String, Vec<VertexTable>, Option<String>);
        let mut made: BTreeMap<Vec<String>, Made> = BTreeMap::new();
        // The type the keys of a union path's nodes are cast to, if its
        // vertex tables' keys are of one type.
        let mut key_types: BTreeMap<String, Option<String>> = BTreeMap::new();
        let mut unnamed = 0;
        let mut paths = Vec::new();
        for path in std::mem::take(&mut pattern.paths) {
            if !path.elements.iter().any(|e| searched(&path, e)) {
                paths.push(path);
                continue;
            }
            let whole =
                path.var.is_some() || path.selector != Selector::All || path.mode != Mode::Walk;
            if whole && path.elements.len() > 3 {
                return Err(plan(
                    "in GRAPH_TABLE: a path mode over a path of several edges is not supported yet"
                        .to_string(),
                ));
            }
            let mut run: Vec<Element> = Vec::new();
            let mut elements = path.elements.iter().cloned().peekable();
            while let Some(element) = elements.next() {
                if !searched(&path, &element) {
                    run.push(element);
                    continue;
                }
                let Element::Edge(mut spec, direction, quantifier) = element else {
                    unreachable!("a searched element is an edge")
                };
                let tables = tables_of(&spec);
                let names: Vec<String> = tables.iter().map(|e| e.name.clone()).collect();
                let shown = match tables.as_slice() {
                    [edge] => format!(
                        "two vertex tables ({} and {})",
                        edge.source_vertex
                            .as_deref()
                            .map_or("", |v| graph.spelled(v)),
                        edge.destination_vertex
                            .as_deref()
                            .map_or("", |v| graph.spelled(v)),
                    ),
                    _ => format!(
                        "several edge tables ({})",
                        names
                            .iter()
                            .map(|n| graph.spelled(n))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                };
                // Its cost is of each edge table's rows too.
                let cost = match &spec.cost {
                    None => None,
                    Some(cost) => {
                        let parsed = parse_sql_expr(cost)?;
                        let mut other = None;
                        let _ = ast::visit_expressions(&parsed, |e| {
                            if let ast::Expr::CompoundIdentifier(parts) = e {
                                let first = context.normalize_ident(parts[0].clone());
                                if spec.var.as_deref() != Some(first.as_str()) || parts.len() != 2 {
                                    other = Some(e.to_string());
                                }
                            }
                            ControlFlow::<()>::Continue(())
                        });
                        if let Some(other) = other {
                            return Err(plan(format!(
                                "in GRAPH_TABLE: the COST in a repeated edge over {shown} reads {other}; it can read the edge's own properties only, as COST e.weight"
                            )));
                        }
                        Some((cost.clone(), parsed))
                    }
                };
                // Its condition is of each edge table's rows: it reads the
                // edge alone, and a property a table lacks is NULL there.
                let condition = match &spec.condition {
                    None => None,
                    Some(condition) => {
                        let parsed = parse_sql_expr(condition)?;
                        let mut other = None;
                        let _ = ast::visit_expressions(&parsed, |e| {
                            if let ast::Expr::CompoundIdentifier(parts) = e {
                                let first = context.normalize_ident(parts[0].clone());
                                if spec.var.as_deref() != Some(first.as_str()) || parts.len() != 2 {
                                    other = Some(e.to_string());
                                }
                            }
                            ControlFlow::<()>::Continue(())
                        });
                        if let Some(other) = other {
                            return Err(plan(format!(
                                "in GRAPH_TABLE: the condition in a repeated edge over {shown} reads {other}; it can read the edge's own properties only, as e.since > 2020"
                            )));
                        }
                        Some((condition.clone(), parsed))
                    }
                };
                let label = match &condition {
                    Some((text, _)) => format!("{} WHERE {text}", names.join("|")),
                    None => names.join("|"),
                };
                let label = match &cost {
                    Some((text, _)) => format!("{label} COST {text}"),
                    None => label,
                };
                let made_key: Vec<String> = names.iter().cloned().chain([label.clone()]).collect();
                // The union of the tables, and of their vertex tables' keys.
                let (nodes_name, edges_name, vertices, key_type) = match made.get(&made_key) {
                    Some(made) => made.clone(),
                    None => {
                        let mut vertices: Vec<&VertexTable> = Vec::new();
                        let mut ends = Vec::new();
                        for edge in &tables {
                            let (Some(source), Some(destination)) = (
                                graph.endpoint_vertex(edge, true),
                                graph.endpoint_vertex(edge, false),
                            ) else {
                                return Err(plan(format!(
                                    "in GRAPH_TABLE: a repeated edge over {shown} needs each edge table to say which vertex tables it joins, and '{}' does not; add REFERENCES to its SOURCE KEY and DESTINATION KEY",
                                    graph.spelled(&edge.name)
                                )));
                            };
                            for v in [source, destination] {
                                if !v.key_columns.is_empty() {
                                    return Err(plan(format!(
                                        "in GRAPH_TABLE: a repeated edge over {shown} does not take a vertex table with a key of several columns ('{}') yet",
                                        graph.spelled(&v.name)
                                    )));
                                }
                                if !vertices.iter().any(|t| t.name == v.name) {
                                    vertices.push(v);
                                }
                            }
                            ends.push((source, destination));
                        }
                        let number = UNION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let nodes_name = format!("__ursa_union_nodes_{number}");
                        let edges_name = format!("__ursa_union_edges_{number}");
                        let scan = |context: &dyn RelationPlannerContext,
                                    table: &TableReference|
                         -> Result<LogicalPlanBuilder> {
                            LogicalPlanBuilder::scan(
                                table.clone(),
                                self.graph_source(&graph, table, context)?,
                                None,
                            )
                        };
                        let column = |table: &TableReference, name: &str| {
                            Expr::Column(Column::new(Some(table.clone()), name))
                        };
                        let mut nodes: Option<LogicalPlanBuilder> = None;
                        let mut types: Vec<DataType> = Vec::new();
                        for v in &vertices {
                            let rows = scan(&*context, &v.table)?;
                            let (_, key) = rows
                                .schema()
                                .qualified_field_with_unqualified_name(&v.key)?;
                            types.push(key.data_type().clone());
                            let keys =
                                rows.project(vec![
                                    tagged(tag(v), column(&v.table, &v.key)).alias("id")
                                ])?;
                            nodes = Some(match nodes {
                                Some(nodes) => nodes.union(keys.build()?)?,
                                None => keys,
                            });
                        }
                        let mut rows: Option<LogicalPlanBuilder> = None;
                        let mut read: BTreeMap<String, bool> = BTreeMap::new();
                        let mut cost_read: BTreeMap<String, bool> = BTreeMap::new();
                        for (edge, (source, destination)) in tables.iter().zip(&ends) {
                            let mut rows_of = scan(&*context, &edge.table)?;
                            let schema = rows_of.schema().clone();
                            // What is written of the edge, of this table's
                            // rows: a property it lacks is NULL.
                            let mut of_table = |parsed: &ast::Expr,
                                                read: &mut BTreeMap<String, bool>|
                             -> Result<Expr> {
                                let mut of_table = parsed.clone();
                                let mut failed = None;
                                let _ = ast::visit_expressions_mut(&mut of_table, |e| {
                                    if let ast::Expr::CompoundIdentifier(parts) = e {
                                        let property = context.normalize_ident(parts[1].clone());
                                        let has =
                                            schema.fields().iter().any(|f| f.name() == &property);
                                        *read.entry(property.clone()).or_default() |= has;
                                        let text = match has {
                                            true => quoted(&property),
                                            false => "NULL".to_string(),
                                        };
                                        match parse_sql_expr(&text) {
                                            Ok(column) => *e = column,
                                            Err(error) => failed = Some(error),
                                        }
                                    }
                                    ControlFlow::<()>::Continue(())
                                });
                                if let Some(error) = failed {
                                    return Err(error);
                                }
                                context.sql_to_expr(of_table, &schema)
                            };
                            if let Some((_, parsed)) = &condition {
                                let kept = of_table(parsed, &mut read)?;
                                rows_of = rows_of.filter(kept)?;
                            }
                            let mut columns = vec![
                                tagged(tag(source), column(&edge.table, &edge.source)).alias("src"),
                                tagged(tag(destination), column(&edge.table, &edge.destination))
                                    .alias("dst"),
                            ];
                            if let Some((written, parsed)) = &cost {
                                let cost = of_table(parsed, &mut cost_read)?;
                                let data_type = cost.get_type(&schema)?;
                                if !data_type.is_numeric() && !data_type.is_null() {
                                    return Err(plan(format!(
                                        "in GRAPH_TABLE: the COST in a repeated edge over {shown} is a number read of one edge, as COST e.weight; '{written}' is {data_type} in '{}'",
                                        graph.spelled(&edge.name)
                                    )));
                                }
                                columns.push(cast(cost, DataType::Float64).alias("cost"));
                            }
                            let ends = rows_of.project(columns)?;
                            rows = Some(match rows {
                                Some(rows) => rows.union(ends.build()?)?,
                                None => ends,
                            });
                        }
                        if let Some((property, _)) = read.iter().find(|(_, has)| !**has) {
                            return Err(plan(format!(
                                "in GRAPH_TABLE: the condition in a repeated edge over {shown} reads '{property}', which none of them has"
                            )));
                        }
                        if let Some((property, _)) = cost_read.iter().find(|(_, has)| !**has) {
                            return Err(plan(format!(
                                "in GRAPH_TABLE: the COST in a repeated edge over {shown} reads '{property}', which none of them has"
                            )));
                        }
                        for (name, plan) in [(&nodes_name, nodes), (&edges_name, rows)] {
                            let plan = plan.expect("several tables").build()?;
                            let view: Arc<dyn TableSource> =
                                provider_as_source(Arc::new(ViewTable::new(plan, None)));
                            UNIONS.with(|unions| unions.borrow_mut().insert(name.clone(), view));
                            unions.0.push(name.clone());
                        }
                        extended.vertex_tables.push(VertexTable {
                            name: nodes_name.clone(),
                            table: TableReference::bare(nodes_name.clone()),
                            key: "id".to_string(),
                            key_columns: Vec::new(),
                            labels: Vec::new(),
                        });
                        extended.edge_tables.push(super::EdgeTable {
                            // What the result's pattern says the edge is.
                            name: label.clone(),
                            table: TableReference::bare(edges_name.clone()),
                            source: "src".to_string(),
                            destination: "dst".to_string(),
                            source_columns: Vec::new(),
                            destination_columns: Vec::new(),
                            source_vertex: Some(nodes_name.clone()),
                            destination_vertex: Some(nodes_name.clone()),
                            labels: Vec::new(),
                        });
                        let vertices: Vec<VertexTable> = vertices.into_iter().cloned().collect();
                        let key_type = match types.split_first() {
                            Some((first, rest)) if rest.iter().all(|t| t == first) => match first {
                                DataType::Int8 => Some("TINYINT"),
                                DataType::Int16 => Some("SMALLINT"),
                                DataType::Int32 => Some("INTEGER"),
                                DataType::Int64 => Some("BIGINT"),
                                DataType::UInt8 => Some("TINYINT UNSIGNED"),
                                DataType::UInt16 => Some("SMALLINT UNSIGNED"),
                                DataType::UInt32 => Some("INTEGER UNSIGNED"),
                                DataType::UInt64 => Some("BIGINT UNSIGNED"),
                                _ => None,
                            },
                            _ => None,
                        }
                        .map(str::to_string);
                        made.insert(
                            made_key,
                            (
                                nodes_name.clone(),
                                label.clone(),
                                vertices.clone(),
                                key_type.clone(),
                            ),
                        );
                        (nodes_name, label, vertices, key_type)
                    }
                };
                let vertices: Vec<&VertexTable> = vertices.iter().collect();
                // The nodes written at its two ends, named.
                let mut name = |spec: &mut Spec| {
                    spec.var
                        .get_or_insert_with(|| {
                            unnamed += 1;
                            format!("{PATH_ELEMENT}u{unnamed}")
                        })
                        .clone()
                };
                let Some(Element::Node(mut left)) = run.pop() else {
                    unreachable!("an edge follows a node")
                };
                let Some(Element::Node(mut right)) = elements.next() else {
                    unreachable!("a node follows an edge")
                };
                let (left_name, right_name) = (name(&mut left), name(&mut right));
                // The union's rows have the cost in a column: the edge is
                // named to read it.
                let costed = cost.as_ref().map(|_| name(&mut spec));
                // The union's node at an end: the written node's, by its
                // conditions if they read it alone.
                let mut end = |written: &Spec, written_name: &str| -> Result<Spec> {
                    unnamed += 1;
                    // Named after the node it stands for: the result's
                    // pattern says the edge goes from and to that one.
                    let var = format!("{}{unnamed}_{written_name}", super::pattern::UNION_END);
                    let alone = match &written.condition {
                        None => true,
                        Some(condition) => {
                            let mut alone = true;
                            let _ = ast::visit_expressions(&parse_sql_expr(condition)?, |e| {
                                if let ast::Expr::CompoundIdentifier(parts) = e {
                                    let first = context.normalize_ident(parts[0].clone());
                                    alone &= first == written_name;
                                }
                                ControlFlow::<()>::Continue(())
                            });
                            alone
                        }
                    };
                    let bound = written.condition.is_some() || !written.labels.is_empty();
                    let condition = (alone && bound).then(|| {
                        let labels = match written.labels.is_empty() {
                            true => String::new(),
                            false => format!(
                                ":{}",
                                written
                                    .labels
                                    .iter()
                                    .map(|l| match l.as_str() {
                                        ANY_LABEL => l.clone(),
                                        _ => quoted(l),
                                    })
                                    .collect::<Vec<_>>()
                                    .join("|")
                            ),
                        };
                        let condition = written
                            .condition
                            .as_ref()
                            .map(|c| format!(" WHERE {c}"))
                            .unwrap_or_default();
                        let body = format!(
                            "{} MATCH ({}{labels}{condition}) COLUMNS ({} AS id)",
                            quoted(&graph.name),
                            quoted(written_name),
                            tagged_sql(written_name, &vertices)
                        );
                        format!(
                            "{}.\"id\" IN (SELECT id FROM {}({}))",
                            quoted(&var),
                            super::pattern::FUNCTION,
                            text(&body)
                        )
                    });
                    conditions.push(format!(
                        "{}.\"id\" = {}",
                        quoted(&var),
                        tagged_sql(written_name, &vertices)
                    ));
                    Ok(Spec {
                        var: Some(var),
                        labels: vec![nodes_name.clone()],
                        condition,
                        cost: None,
                    })
                };
                let (start, finish) = (end(&left, &left_name)?, end(&right, &right_name)?);
                if let Some(var) = &spec.var {
                    edges.insert(var.clone(), shown.clone());
                }
                if let Some(var) = path.var.as_ref().filter(|_| whole) {
                    union_paths.insert(var.clone(), shown.clone());
                    key_types.insert(var.clone(), key_type.clone());
                }
                run.push(Element::Node(left));
                paths.push(PathPattern {
                    var: None,
                    selector: Selector::All,
                    mode: Mode::Walk,
                    elements: std::mem::take(&mut run),
                });
                paths.push(PathPattern {
                    var: path.var.clone().filter(|_| whole),
                    selector: path.selector,
                    mode: path.mode,
                    elements: vec![
                        Element::Node(start),
                        Element::Edge(
                            Spec {
                                cost: costed
                                    .as_ref()
                                    .map(|edge| format!("{}.\"cost\"", quoted(edge))),
                                var: spec.var.clone(),
                                labels: vec![edges_name],
                                condition: None,
                            },
                            direction,
                            quantifier,
                        ),
                        Element::Node(finish),
                    ],
                });
                // The path goes on from the node at its end: written once,
                // in a path of its own, and named again where it goes on.
                if elements.peek().is_some() {
                    paths.push(PathPattern {
                        var: None,
                        selector: Selector::All,
                        mode: Mode::Walk,
                        elements: vec![Element::Node(right)],
                    });
                    run.push(Element::Node(Spec {
                        var: Some(right_name),
                        ..Spec::default()
                    }));
                } else {
                    run.push(Element::Node(right));
                }
            }
            paths.push(PathPattern {
                var: None,
                selector: Selector::All,
                mode: Mode::Walk,
                elements: run,
            });
        }
        // A node or an edge without a label is one of the graph's own
        // tables, not of a union.
        let all = |names: Vec<&String>| names.into_iter().cloned().collect::<Vec<_>>();
        let specs = |paths: &[PathPattern]| -> Vec<Spec> {
            let elements = paths.iter().flat_map(|p| &p.elements);
            elements
                .map(|e| match e {
                    Element::Node(spec) | Element::Edge(spec, ..) => spec.clone(),
                })
                .collect()
        };
        // The variables that have a label somewhere.
        let labeled: BTreeSet<String> = specs(&paths)
            .into_iter()
            .filter(|s| !s.labels.is_empty())
            .filter_map(|s| s.var)
            .collect();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for path in &mut paths {
            for element in &mut path.elements {
                let (spec, every) = match element {
                    Element::Node(spec) => (
                        spec,
                        all(graph.vertex_tables.iter().map(|v| &v.name).collect()),
                    ),
                    Element::Edge(spec, ..) => (
                        spec,
                        all(graph.edge_tables.iter().map(|e| &e.name).collect()),
                    ),
                };
                let open = spec.labels.iter().any(|l| l == ANY_LABEL);
                // A variable written several times is labeled once.
                let unlabeled = spec.labels.is_empty()
                    && match &spec.var {
                        None => true,
                        Some(var) => !labeled.contains(var) && seen.insert(var.clone()),
                    };
                if open || unlabeled {
                    spec.labels = every;
                }
            }
        }
        pattern.paths = paths;
        // What reads the union's rows is refused.
        let mut texts = vec![pattern.columns.clone()];
        texts.extend(pattern.condition.clone());
        // ONE ROW PER reads its path in hidden columns.
        let per_row = pattern.rows.is_some() || pattern.columns.contains(ROWS);
        let mut refused = None;
        for item in parse_select_items(&texts.join(", "))? {
            let _ = ast::visit_expressions(&item, |e| {
                let reads = |ident: &ast::Ident, of: &BTreeMap<String, String>| {
                    let name = context.normalize_ident(ident.clone());
                    of.get(&name).map(|tables| (name, tables.clone()))
                };
                match e {
                    ast::Expr::CompoundIdentifier(parts) => {
                        if let Some((edge, tables)) = reads(&parts[0], &edges) {
                            refused = Some(format!(
                                "edge '{edge}' is repeated over {tables}, so its properties are not read yet; what a cheapest path costs is path_cost(p)"
                            ));
                        }
                    }
                    ast::Expr::Function(function) => {
                        let name = function.name.to_string().to_lowercase();
                        let argument = match &function.args {
                            ast::FunctionArguments::List(list) => match list.args.as_slice() {
                                [FunctionArg::Unnamed(FunctionArgExpr::Expr(
                                    ast::Expr::Identifier(ident),
                                ))] => Some(ident),
                                _ => None,
                            },
                            _ => None,
                        };
                        let listed = matches!(name.as_str(), "vertices" | "edges" | "element_id");
                        if let Some(ident) = argument.filter(|_| listed) {
                            let read = reads(ident, &union_paths).or_else(|| reads(ident, &edges));
                            // The nodes of a path are read, by their keys.
                            let read = read.filter(|(var, _)| {
                                name != "vertices" || per_row || !union_paths.contains_key(var)
                            });
                            if let Some((var, tables)) = read {
                                refused = Some(match per_row {
                                    true if union_paths.contains_key(&var) => format!(
                                        "ONE ROW PER is not available yet for a repeated edge over {tables}; vertices() gives its path's nodes"
                                    ),
                                    _ => format!(
                                        "{name}({var}) is not available yet for a repeated edge over {tables}; path_length() and vertices() are, and so are the nodes at its two ends"
                                    ),
                                });
                            }
                        }
                    }
                    _ => {}
                }
                ControlFlow::<()>::Continue(())
            });
        }
        if let Some(refused) = refused {
            return Err(plan(format!("in GRAPH_TABLE: {refused}")));
        }
        // vertices(p) of such a path: the nodes' keys, without their tables.
        let keys_of = |text: &str| -> Result<String> {
            let mut items = parse_select_items(text)?;
            let mut failed = None;
            for item in &mut items {
                let _ = ast::visit_expressions_mut(item, |e| {
                    let ast::Expr::Function(function) = &*e else {
                        return ControlFlow::<()>::Continue(());
                    };
                    let path = match &function.args {
                        ast::FunctionArguments::List(list) => match list.args.as_slice() {
                            [FunctionArg::Unnamed(FunctionArgExpr::Expr(ast::Expr::Identifier(
                                ident,
                            )))] => Some(context.normalize_ident(ident.clone())),
                            _ => None,
                        },
                        _ => None,
                    };
                    let key_type = path.as_ref().and_then(|p| key_types.get(p));
                    if function.name.to_string().eq_ignore_ascii_case("vertices") {
                        if let Some(key_type) = key_type {
                            let keys = format!("{}({e})", super::composite::UNION_KEYS);
                            let keys = match key_type {
                                Some(key_type) => format!("CAST({keys} AS {key_type}[])"),
                                None => keys,
                            };
                            match parse_sql_expr(&keys) {
                                Ok(keys) => *e = keys,
                                Err(error) => failed = Some(error),
                            }
                        }
                    }
                    ControlFlow::<()>::Continue(())
                });
            }
            match failed {
                Some(error) => Err(error),
                None => Ok(items
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")),
            }
        };
        if !key_types.is_empty() && !per_row {
            pattern.columns = keys_of(&pattern.columns)?;
            if let Some(condition) = &pattern.condition {
                pattern.condition = Some(keys_of(condition)?);
            }
        }
        conditions.extend(pattern.condition.take().map(|c| format!("({c})")));
        pattern.condition = Some(conditions.join(" AND "));
        Ok((pattern, Arc::new(extended), unions))
    }
}

/// The columns [`rows_of_a_path`] adds to a pattern's `COLUMNS`, and those
/// [`GraphRelationPlanner::one_row_per`] adds to the match: `__ursa_rows_…`.
const ROWS: &str = "__ursa_rows_";

/// What a pattern's `ONE ROW PER VERTEX` or `ONE ROW PER STEP` leaves to do
/// once the pattern is matched (see [`rows_of_a_path`]).
struct PathRows {
    rows: super::pattern::Rows,
    /// `COLUMNS` as written, with what it reads of the match replaced by the
    /// hidden columns that hold it.
    columns: Vec<ast::SelectItem>,
    /// The pattern's nodes and edges alone, every one named: lowered to find
    /// which tables the path's are rows of.
    probe: super::pattern::Pattern,
    /// The path's nodes and edges, by their names in `probe`.
    nodes: Vec<String>,
    edges: Vec<String>,
    /// Per variable of the clause, whether `COLUMNS` reads a property of it.
    read: Vec<bool>,
}

/// `pattern` without its `ONE ROW PER VERTEX` or `ONE ROW PER STEP`, if it
/// has one, and what is left to do with its match (URSA-34).
///
/// The match is one row per match, as always, and returns the path's
/// `vertices` and `edges` in hidden columns. `COLUMNS` is split: what reads
/// the pattern's own variables (`a.name`, `path_length(p)`, `sum(k.amount)`)
/// is computed by the match, in a hidden column each; what reads the clause's
/// variables (`x.name`) is read after, from the rows
/// [`GraphRelationPlanner::one_row_per`] joins to each vertex or step.
/// `element_id(x)` is then the key or edge row the step holds, and
/// `element_number(x)` the element's place in the path: vertices at 1, 3, 5
/// and so on, the edges between them at 2, 4.
fn rows_of_a_path(
    pattern: &mut super::pattern::Pattern,
    context: &dyn RelationPlannerContext,
) -> Result<Option<PathRows>> {
    use super::pattern::{Element, Mode, Selector, PATH_ELEMENT};
    let Some(rows) = pattern.rows.take() else {
        return Ok(None);
    };
    let clause = rows.clause();
    for path in &pattern.paths {
        let elements = path.elements.iter().map(|e| match e {
            Element::Node(spec) | Element::Edge(spec, ..) => spec.var.as_ref(),
        });
        for var in elements.chain([path.var.as_ref()]).flatten() {
            if rows.vars.contains(var) {
                return Err(plan(format!(
                    "in GRAPH_TABLE: {clause} names '{var}', which the pattern names too; give the row's variable a name of its own"
                )));
            }
        }
    }
    let chosen = match &rows.path {
        Some(name) => pattern
            .paths
            .iter()
            .position(|p| p.var.as_ref() == Some(name))
            .ok_or_else(|| {
                plan(format!(
                    "in GRAPH_TABLE: {clause} … IN ({name}) names no path of the pattern; name the path, as {name} = (a)-[e]->*(b)"
                ))
            })?,
        None if pattern.paths.len() == 1 => 0,
        None => {
            return Err(plan(format!(
                "in GRAPH_TABLE: the pattern has several paths, so {clause} says which one's rows it gives: name the path, as p = (a)-[e]->*(b), and write IN (p) after the clause's variables"
            )))
        }
    };
    let quoted = |v: &str| format!("\"{}\"", v.replace('"', "\"\""));
    // The path's vertices and edges, as the match returns them. A path that
    // is one node has no path variable to read them from.
    let lists = match pattern.paths[chosen].elements.as_mut_slice() {
        [Element::Node(node)] => {
            let node = node.var.get_or_insert_with(|| format!("{PATH_ELEMENT}r0"));
            vec![format!(
                "make_array(element_id({})) AS \"{ROWS}vertices\"",
                quoted(node)
            )]
        }
        _ => {
            let path = pattern.paths[chosen]
                .var
                .get_or_insert_with(|| format!("{ROWS}path"));
            vec![
                format!("vertices({}) AS \"{ROWS}vertices\"", quoted(path)),
                format!("edges({}) AS \"{ROWS}edges\"", quoted(path)),
            ]
        }
    };
    // The pattern's nodes and edges alone, each with a name.
    let mut probe = pattern.clone();
    probe.condition = None;
    probe.columns = "1".to_string();
    let (mut nodes, mut edges) = (Vec::new(), Vec::new());
    let mut unnamed = 0;
    for (i, path) in probe.paths.iter_mut().enumerate() {
        path.var = None;
        path.selector = Selector::All;
        path.mode = Mode::Walk;
        for element in &mut path.elements {
            let (spec, names) = match element {
                Element::Node(spec) => (spec, &mut nodes),
                Element::Edge(spec, _, quantifier) => {
                    *quantifier = None;
                    (spec, &mut edges)
                }
            };
            spec.condition = None;
            let name = spec.var.get_or_insert_with(|| {
                unnamed += 1;
                format!("{PATH_ELEMENT}r{unnamed}")
            });
            if i == chosen {
                names.push(name.clone());
            }
        }
    }
    if rows.step() && edges.is_empty() {
        return Err(plan(
            "in GRAPH_TABLE: ONE ROW PER STEP needs a path with an edge, as (a)-[e]->*(b); for a path that is one node, use ONE ROW PER VERTEX (x)"
                .to_string(),
        ));
    }
    let mut split = SplitColumns {
        vars: &rows.vars,
        clause,
        context,
        hidden: lists,
        failed: None,
    };
    let mut columns = parse_select_items(&pattern.columns)?;
    for item in &mut columns {
        let (expr, unnamed) = match item {
            ast::SelectItem::UnnamedExpr(expr) => (expr, true),
            ast::SelectItem::ExprWithAlias { expr, .. } => (expr, false),
            ast::SelectItem::QualifiedWildcard(
                ast::SelectItemQualifiedWildcardKind::ObjectName(name),
                _,
            ) => {
                // A variable of the pattern: the match returns its properties.
                let of_rows = name
                    .0
                    .last()
                    .and_then(|p| p.as_ident())
                    .is_some_and(|ident| split.slot(ident).is_some());
                if !of_rows {
                    split.hidden.push(item.to_string());
                }
                continue;
            }
            _ => continue,
        };
        // A property of a variable of the pattern, returned as it is: the
        // match returns it, under its variable's name.
        if unnamed && matches!(expr, ast::Expr::CompoundIdentifier(_)) && !split.reads_rows(expr) {
            let property = expr.to_string();
            if !split.hidden.contains(&property) {
                split.hidden.push(property);
            }
            continue;
        }
        let written = expr.clone();
        let _ = VisitMut::visit(expr, &mut split);
        if let Some(error) = split.failed.take() {
            return Err(error);
        }
        // A column is named as it would be without the clause.
        if unnamed && *expr != written {
            let alias = match &written {
                ast::Expr::CompoundIdentifier(parts) => parts.last().cloned(),
                _ => None,
            };
            *item = ast::SelectItem::ExprWithAlias {
                expr: expr.clone(),
                alias: alias.unwrap_or_else(|| ast::Ident::with_quote('"', written.to_string())),
            };
        }
    }
    // The clause's variables whose rows are read.
    let mut read = vec![false; rows.vars.len()];
    for item in &columns {
        let mut mark = |ident: Option<&ast::Ident>| {
            if let Some(slot) = ident.and_then(|ident| split.slot(ident)) {
                read[slot] = true;
            }
        };
        match item {
            ast::SelectItem::QualifiedWildcard(
                ast::SelectItemQualifiedWildcardKind::ObjectName(name),
                _,
            ) => mark(name.0.last().and_then(|p| p.as_ident())),
            other => {
                let _ = ast::visit_expressions(other, |e| {
                    if let ast::Expr::CompoundIdentifier(parts) = e {
                        mark(parts.first());
                    }
                    ControlFlow::<()>::Continue(())
                });
            }
        }
    }
    let hidden = split.hidden;
    pattern.columns = hidden.join(", ");
    Ok(Some(PathRows {
        rows,
        columns,
        probe,
        nodes,
        edges,
        read,
    }))
}

/// Splits a `COLUMNS` expression of a pattern with `ONE ROW PER VERTEX` or
/// `ONE ROW PER STEP` (see [`rows_of_a_path`]): from the top, each part that
/// reads none of the clause's variables becomes a hidden column of the
/// match, named in its place; the clause's functions of its variables are
/// then written out.
struct SplitColumns<'a> {
    /// The clause's variables.
    vars: &'a [String],
    clause: &'static str,
    context: &'a dyn RelationPlannerContext,
    /// The match's hidden columns, as `COLUMNS` items.
    hidden: Vec<String>,
    failed: Option<DataFusionError>,
}

impl SplitColumns<'_> {
    /// Which of the clause's variables `ident` is.
    fn slot(&self, ident: &ast::Ident) -> Option<usize> {
        let name = self.context.normalize_ident(ident.clone());
        self.vars.iter().position(|v| *v == name)
    }

    /// Whether `expr` reads one of the clause's variables.
    fn reads_rows(&self, expr: &ast::Expr) -> bool {
        ast::visit_expressions(expr, |e| {
            let first = match e {
                ast::Expr::Identifier(ident) => Some(ident),
                ast::Expr::CompoundIdentifier(parts) => parts.first(),
                _ => None,
            };
            match first.is_some_and(|ident| self.slot(ident).is_some()) {
                true => ControlFlow::Break(()),
                false => ControlFlow::Continue(()),
            }
        })
        .is_break()
    }

    /// A function call's name, and which of the clause's variables its one
    /// argument is, if it is one.
    fn call(&self, expr: &ast::Expr) -> Option<(String, Option<usize>)> {
        let ast::Expr::Function(function) = expr else {
            return None;
        };
        let argument = match &function.args {
            ast::FunctionArguments::List(list) => match list.args.as_slice() {
                [FunctionArg::Unnamed(FunctionArgExpr::Expr(ast::Expr::Identifier(ident)))] => {
                    self.slot(ident)
                }
                _ => None,
            },
            _ => None,
        };
        Some((function.name.to_string().to_lowercase(), argument))
    }

    fn fail(&mut self, message: String) -> ControlFlow<()> {
        self.failed = Some(plan(format!("in GRAPH_TABLE: {message}")));
        ControlFlow::Break(())
    }
}

impl ast::VisitorMut for SplitColumns<'_> {
    type Break = ();

    fn pre_visit_expr(&mut self, expr: &mut ast::Expr) -> ControlFlow<()> {
        let clause = self.clause;
        if matches!(expr, ast::Expr::Identifier(ident) if ident.value.starts_with(ROWS)) {
            return ControlFlow::Continue(());
        }
        let call = self.call(expr);
        if let Some((name, None)) = &call {
            if name == "element_number" {
                return self.fail(format!(
                    "element_number() takes a variable of {clause}, as element_number({}): its place in the path",
                    self.vars[0]
                ));
            }
        }
        if self.reads_rows(expr) {
            let refused = match (&*expr, call) {
                (_, Some((name, _)))
                    if !matches!(name.as_str(), "element_id" | "element_number")
                        && super::path_search::FUNCTIONS
                            .iter()
                            .map(|(f, _)| *f)
                            .chain([
                                "same",
                                "all_different",
                                super::pattern::IS_LABELED,
                                super::pattern::IS_SOURCE,
                                super::pattern::IS_DESTINATION,
                            ])
                            .any(|f| f == name) =>
                {
                    Some(format!(
                        "{name}() does not take a variable of {clause} yet; of such a variable there are its properties, element_id() and element_number()"
                    ))
                }
                (
                    ast::Expr::Subquery(_)
                    | ast::Expr::Exists { .. }
                    | ast::Expr::InSubquery { .. },
                    _,
                ) => Some(format!(
                    "a subquery in COLUMNS cannot read a variable of {clause} yet; return what it needs as a column and use it outside the GRAPH_TABLE"
                )),
                _ => None,
            };
            return match refused {
                Some(refused) => self.fail(refused),
                None => ControlFlow::Continue(()),
            };
        }
        // Read from the match alone: the match computes it.
        if !matches!(expr, ast::Expr::Value(_)) {
            let name = format!("{ROWS}c{}", self.hidden.len());
            self.hidden.push(format!("{expr} AS \"{name}\""));
            *expr = ast::Expr::Identifier(ast::Ident::with_quote('"', name));
        }
        ControlFlow::Continue(())
    }

    fn post_visit_expr(&mut self, expr: &mut ast::Expr) -> ControlFlow<()> {
        let step = format!("\"{ROWS}step\"");
        let key = |slot: usize| format!("\"{ROWS}key_{slot}\"");
        let written = match self.call(expr) {
            Some((name, Some(slot))) if name == "element_id" => key(slot),
            Some((name, Some(0))) if name == "element_number" => format!("(2 * {step} - 1)"),
            Some((name, Some(slot))) if name == "element_number" => format!(
                "(CASE WHEN {} IS NOT NULL THEN 2 * {step}{} END)",
                key(slot),
                if slot == 2 { " + 1" } else { "" }
            ),
            _ => return ControlFlow::Continue(()),
        };
        match parse_sql_expr(&written) {
            Ok(written) => *expr = written,
            Err(error) => {
                self.failed = Some(error);
                return ControlFlow::Break(());
            }
        }
        ControlFlow::Continue(())
    }
}

/// `pattern` with each path variable over several single edges, `p =
/// (a)-[e]->(b)-[f]->(c)`, read from the path's nodes and edges (URSA-34):
/// `vertices(p)` is the nodes' keys, `edges(p)` the edges' rows in their
/// tables and `path_length(p)` the number of edges. The path is then a path
/// without a variable, planned as any other; its unnamed nodes and edges get
/// names to be read by ([`super::pattern::PATH_ELEMENT`]).
///
/// A path with a quantified edge, a selector or a mode is left as it is: it
/// is a search, of one edge between two nodes for now.
fn paths_of_single_edges(
    mut pattern: super::pattern::Pattern,
    context: &dyn RelationPlannerContext,
) -> Result<super::pattern::Pattern> {
    use super::pattern::{Element, Mode, Selector, PATH_ELEMENT};
    // Per path variable, its nodes and its edges, first to last.
    let mut paths: BTreeMap<String, (Vec<String>, Vec<String>)> = BTreeMap::new();
    let mut unnamed = 0;
    let taken: BTreeSet<String> = pattern
        .paths
        .iter()
        .flat_map(|p| &p.elements)
        .filter_map(|element| match element {
            Element::Node(spec) | Element::Edge(spec, ..) => spec.var.clone(),
        })
        .collect();
    for path in &mut pattern.paths {
        let edges = path
            .elements
            .iter()
            .filter(|e| matches!(e, Element::Edge(..)));
        let single = edges
            .clone()
            .all(|e| matches!(e, Element::Edge(_, _, None)));
        let joined = path.selector == Selector::All && path.mode == Mode::Walk;
        if path.var.is_none() || !joined || !single || edges.count() < 2 {
            continue;
        }
        let var = path.var.take().expect("checked");
        if taken.contains(&var) || paths.contains_key(&var) {
            return Err(plan(format!(
                "in GRAPH_TABLE: '{var}' names a path and another variable; give the path its own name"
            )));
        }
        let (mut nodes, mut edges) = (Vec::new(), Vec::new());
        for element in &mut path.elements {
            let (spec, names) = match element {
                Element::Node(spec) => (spec, &mut nodes),
                Element::Edge(spec, ..) => (spec, &mut edges),
            };
            let name = spec.var.get_or_insert_with(|| {
                unnamed += 1;
                format!("{PATH_ELEMENT}{unnamed}")
            });
            names.push(name.clone());
        }
        paths.insert(var, (nodes, edges));
    }
    if paths.is_empty() {
        return Ok(pattern);
    }
    if pattern
        .paths
        .iter()
        .any(|p| p.var.as_ref().is_some_and(|v| paths.contains_key(v)))
    {
        return Err(plan(
            "in GRAPH_TABLE: two paths have one name; give each path its own name".to_string(),
        ));
    }

    let mut items = parse_select_items(&pattern.columns)?;
    for item in &mut items {
        // An unnamed path function is named as written: `path_length(p)`.
        if let ast::SelectItem::UnnamedExpr(expr @ ast::Expr::Function(_)) = item {
            if path_function(expr, context).is_some_and(|(_, p)| paths.contains_key(&p)) {
                *item = ast::SelectItem::ExprWithAlias {
                    expr: expr.clone(),
                    alias: ast::Ident::with_quote('"', expr.to_string()),
                };
            }
        }
        single_edge_path_functions(item, &paths, context)?;
    }
    let items: Vec<String> = items.iter().map(|item| item.to_string()).collect();
    pattern.columns = items.join(", ");
    let mut conditions: Vec<&mut String> = pattern.condition.iter_mut().collect();
    for path in &mut pattern.paths {
        for element in &mut path.elements {
            let (Element::Node(spec) | Element::Edge(spec, ..)) = element;
            conditions.extend(spec.condition.iter_mut());
        }
    }
    for condition in conditions {
        let mut expr = parse_sql_expr(condition)?;
        single_edge_path_functions(&mut expr, &paths, context)?;
        *condition = expr.to_string();
    }
    Ok(pattern)
}

/// The path function `expr` is, and the variable it is called with:
/// `("vertices", "p")` for `vertices(p)`.
fn path_function(
    expr: &ast::Expr,
    context: &dyn RelationPlannerContext,
) -> Option<(&'static str, String)> {
    let ast::Expr::Function(f) = expr else {
        return None;
    };
    let [name] = f.name.0.as_slice() else {
        return None;
    };
    let name = name.as_ident()?.value.to_lowercase();
    let (function, _) = super::path_search::FUNCTIONS
        .iter()
        .find(|(f, _)| *f == name)?;
    let FunctionArguments::List(list) = &f.args else {
        return None;
    };
    match list.args.as_slice() {
        [FunctionArg::Unnamed(FunctionArgExpr::Expr(ast::Expr::Identifier(i)))] => {
            Some((function, context.normalize_ident(i.clone())))
        }
        _ => None,
    }
}

/// Rewrite each path function of a path in `paths` (its nodes and its edges)
/// in `node`: see [`paths_of_single_edges`].
fn single_edge_path_functions<V: VisitMut>(
    node: &mut V,
    paths: &BTreeMap<String, (Vec<String>, Vec<String>)>,
    context: &dyn RelationPlannerContext,
) -> Result<()> {
    let ids = |vars: &[String]| {
        let ids: Vec<String> = vars
            .iter()
            .map(|v| format!("element_id(\"{}\")", v.replace('"', "\"\"")))
            .collect();
        format!("make_array({})", ids.join(", "))
    };
    let flow = visit_expressions_mut(node, |expr: &mut ast::Expr| {
        let Some((function, path)) = path_function(expr, context) else {
            return ControlFlow::Continue(());
        };
        let Some((nodes, edges)) = paths.get(&path) else {
            return ControlFlow::Continue(());
        };
        let sql = match function {
            "path_length" => format!("CAST({} AS BIGINT)", edges.len()),
            "vertices" => ids(nodes),
            "edges" => ids(edges),
            "path_cost" => {
                return ControlFlow::Break(plan(format!(
                    "in GRAPH_TABLE: path_cost({path}) is what the edges of a cheapest path cost together, and a cheapest path is one repeated edge between two nodes, as MATCH {path} = ANY CHEAPEST (a)-[e COST e.weight]->*(b)"
                )))
            }
            _ => {
                return ControlFlow::Break(plan(format!(
                    "in GRAPH_TABLE: element_id({path}) of a path of several edges is not supported yet; use vertices({path}) and edges({path})"
                )))
            }
        };
        match parse_sql_expr(&sql) {
            Ok(new) => {
                *expr = new;
                ControlFlow::Continue(())
            }
            Err(e) => ControlFlow::Break(e),
        }
    });
    match flow {
        ControlFlow::Break(e) => Err(e),
        ControlFlow::Continue(()) => Ok(()),
    }
}

/// One SQL expression, as written in a GRAPH_TABLE pattern: all of `text`
/// (#409; the pattern's parser reports leftover text with its position).
fn parse_sql_expr(text: &str) -> Result<ast::Expr> {
    Parser::new(&crate::UrsaDialect::default())
        .try_with_sql(text)
        .and_then(|mut p| {
            let expr = p.parse_expr()?;
            p.expect_token(&Token::EOF)?;
            Ok(expr)
        })
        .map_err(|e| plan(format!("in GRAPH_TABLE: {e} in '{text}'")))
}

/// The `COLUMNS` list, as SQL select items: all of `text`.
fn parse_select_items(text: &str) -> Result<Vec<ast::SelectItem>> {
    Parser::new(&crate::UrsaDialect::default())
        .try_with_sql(text)
        .and_then(|mut p| {
            let items = p.parse_comma_separated(Parser::parse_select_item)?;
            p.expect_token(&Token::EOF)?;
            Ok(items)
        })
        .map_err(|e| plan(format!("in GRAPH_TABLE: {e} in COLUMNS ({text})")))
}

/// The condition written in the searched edge of `segment`, over `edges`, a
/// scan of its edge table: the edge rows, each with a weight that says whether
/// it satisfies the condition (see [`EdgeFilter`]).
///
/// It is read of one edge at a time, so it may read only the edge's own
/// properties: anything else (a node, another variable, the edge before it, a
/// subquery, an aggregate) is refused.
fn edge_filter(
    pattern: &super::pattern::Pattern,
    graph: &PropertyGraph,
    lowered: &super::pattern::Lowered,
    segment: &super::pattern::Segment,
    condition: &super::pattern::EdgeCondition,
    edges: LogicalPlanBuilder,
    context: &mut dyn RelationPlannerContext,
) -> Result<EdgeFilter> {
    let edge = segment.edge.as_str();
    let named = !edge.starts_with("__ursa_");
    let shown = if named { edge } else { "e" };
    let mut expr = parse_sql_expr(&condition.sql)?;
    super::predicates::rewrite(&mut expr, lowered, graph, context)?;
    let others: BTreeSet<&str> = lowered
        .variables
        .iter()
        .map(|v| v.var.as_str())
        .filter(|v| *v != edge)
        .collect();
    let normalize = |i: &ast::Ident| context.normalize_ident(i.clone());
    let refused = expr.visit(&mut OwnColumns {
        edge: shown,
        others: &others,
        normalize: &normalize,
    });
    if let ControlFlow::Break(why) = refused {
        return Err(plan(format!("in GRAPH_TABLE: {why}")));
    }
    // The endpoints under names of their own, then the edge's properties.
    let mut columns: Vec<Expr> = [
        (&segment.source, WEIGHTED_SOURCE),
        (&segment.destination, WEIGHTED_DESTINATION),
    ]
    .into_iter()
    .map(|(name, alias)| Expr::Column(Column::new(Some(segment.edges.clone()), name)).alias(alias))
    .collect();
    match &condition.columns {
        None => columns.extend(edges.schema().iter().map(|(q, f)| {
            Expr::Column(Column::new(q.cloned(), f.name())).alias(f.name().as_str())
        })),
        Some(properties) => columns.extend(properties.iter().map(|(column, name)| {
            Expr::Column(Column::new(Some(segment.edges.clone()), column)).alias(name)
        })),
    }
    let edges = edges.project(columns)?.alias(edge)?.build()?;
    let satisfied = context
        .sql_to_expr(expr, edges.schema())
        .map_err(|e| explain_field_error(e, pattern, &edges))?;
    let over_rows = datafusion::common::tree_node::TreeNode::exists(&satisfied, |e| {
        Ok(matches!(
            e,
            Expr::AggregateFunction(_) | Expr::WindowFunction(_)
        ))
    })?;
    if over_rows {
        return Err(plan(format!(
            "in GRAPH_TABLE: the condition in edge '{shown}' of a quantified or searched path is read of one edge at a time, so it cannot aggregate; for a total over a path, return edges(p) and aggregate outside the GRAPH_TABLE"
        )));
    }
    let data_type = satisfied.get_type(edges.schema())?;
    if !matches!(data_type, DataType::Boolean | DataType::Null) {
        return Err(plan(format!(
            "in GRAPH_TABLE: the condition in edge '{shown}' must be true or false, as {shown}.weight > 1; '{}' is {data_type}",
            condition.sql
        )));
    }
    let end = |name: &str| Expr::Column(Column::new(Some(edge), name));
    // What an edge costs, for the cheapest path: the weight of an edge the
    // condition keeps. A cost that is no number above 0 is read as the
    // largest number (a weight is never negative), which
    // the search refuses when it meets the edge.
    let kept = match &condition.cost {
        None => 1.0f64.lit(),
        Some(cost) => {
            let mut expr = parse_sql_expr(cost)?;
            super::predicates::rewrite(&mut expr, lowered, graph, context)?;
            let refused = expr.visit(&mut OwnColumns {
                edge: shown,
                others: &others,
                normalize: &|i: &ast::Ident| context.normalize_ident(i.clone()),
            });
            if let ControlFlow::Break(why) = refused {
                return Err(plan(format!("in GRAPH_TABLE: {why}")));
            }
            let cost_expr = context
                .sql_to_expr(expr, edges.schema())
                .map_err(|e| explain_field_error(e, pattern, &edges))?;
            let data_type = cost_expr.get_type(edges.schema())?;
            let aggregates = datafusion::common::tree_node::TreeNode::exists(&cost_expr, |e| {
                Ok(matches!(
                    e,
                    Expr::AggregateFunction(_) | Expr::WindowFunction(_)
                ))
            })?;
            if !data_type.is_numeric() || aggregates {
                return Err(plan(format!(
                    "in GRAPH_TABLE: the COST in edge '{shown}' is a number read of one edge, as COST {shown}.weight; '{cost}' is {}",
                    if aggregates {
                        "an aggregate".to_string()
                    } else {
                        data_type.to_string()
                    }
                )));
            }
            let cost_expr = cast(cost_expr, DataType::Float64);
            datafusion::logical_expr::when(
                cost_expr
                    .clone()
                    .gt(0.0f64.lit())
                    .and(cost_expr.clone().lt(f64::INFINITY.lit())),
                cost_expr,
            )
            .otherwise(f64::MAX.lit())?
        }
    };
    // A condition that is NULL does not hold.
    let weight = datafusion::logical_expr::when(cast(satisfied, DataType::Boolean), kept)
        .otherwise(0.0f64.lit())?;
    let edges = LogicalPlanBuilder::from(edges)
        .project(vec![
            end(WEIGHTED_SOURCE).alias(WEIGHTED_SOURCE),
            end(WEIGHTED_DESTINATION).alias(WEIGHTED_DESTINATION),
            weight.alias(weight_column(0)),
        ])?
        .build()?;
    Ok(EdgeFilter {
        edges: Arc::new(edges),
        written: match &condition.cost {
            Some(cost) => format!("{} COST {cost}", condition.sql),
            None => condition.sql.clone(),
        },
    })
}

/// Finds what the condition of a searched edge may not read: it breaks with
/// the refusal, which says what to write instead.
struct OwnColumns<'a> {
    /// The edge variable.
    edge: &'a str,
    /// The pattern's other variables.
    others: &'a BTreeSet<&'a str>,
    normalize: &'a dyn Fn(&ast::Ident) -> String,
}

impl ast::Visitor for OwnColumns<'_> {
    type Break = String;

    fn pre_visit_query(&mut self, _query: &ast::Query) -> ControlFlow<String> {
        let e = self.edge;
        ControlFlow::Break(format!(
            "the condition in edge '{e}' of a quantified or searched path cannot hold a subquery yet; filter the edges in a view (CREATE VIEW kept AS SELECT * FROM … WHERE …) and define a graph over it"
        ))
    }

    fn pre_visit_expr(&mut self, expr: &ast::Expr) -> ControlFlow<String> {
        let e = self.edge;
        let variable = match expr {
            ast::Expr::Identifier(ident) => (self.normalize)(ident),
            ast::Expr::CompoundIdentifier(parts) => (self.normalize)(&parts[0]),
            ast::Expr::Function(f) => {
                let name = f.name.to_string().to_lowercase();
                if matches!(name.as_str(), "prev" | "previous" | "next") {
                    return ControlFlow::Break(format!(
                        "{}() is not supported: the condition in edge '{e}' of a quantified or searched path is read of one edge at a time, so it cannot compare neighbouring edges; for a path of a few edges, write each edge, as (a)-[e1]->(b)-[e2 WHERE e2.ts > e1.ts]->(c)",
                        name.to_uppercase()
                    ));
                }
                return ControlFlow::Continue(());
            }
            _ => return ControlFlow::Continue(()),
        };
        match self.others.contains(variable.as_str()) {
            true => ControlFlow::Break(format!(
                "the condition in edge '{e}' of a quantified or searched path reads '{variable}', but it can read only the edge's own columns, as {e}.weight; put a condition on a node in the node, as (a WHERE a.id = 1), and compare a path's ends in the pattern's WHERE"
            )),
            false => ControlFlow::Continue(()),
        }
    }
}

/// The error for `graph_table(…)` called other than as Ursa's parser writes it.
fn graph_table_usage() -> DataFusionError {
    DataFusionError::Plan(
        "graph_table() takes one string, a GRAPH_TABLE body; write \
         GRAPH_TABLE (graph MATCH (a)-[e]->(b) COLUMNS (a.id, b.id))"
            .to_string(),
    )
}

/// The name a positional argument gives: a bare identifier, or a
/// single-quoted string, which DuckPGQ's documentation writes for the graph,
/// the vertex table and the edge table (`pagerank('snb', 'Person', 'Knows')`;
/// DuckDB 2.0 deprecates the bare form). A string is read as the same name
/// written bare, so it folds to lower case as an unquoted identifier does, as
/// DuckPGQ lowers it.
fn name_argument(arg: &FunctionArg) -> Option<ast::Ident> {
    match arg {
        FunctionArg::Unnamed(FunctionArgExpr::Expr(ast::Expr::Identifier(ident))) => {
            Some(ident.clone())
        }
        FunctionArg::Unnamed(FunctionArgExpr::Expr(ast::Expr::Value(v))) => match &v.value {
            Value::SingleQuotedString(s) => Some(ast::Ident::new(s)),
            _ => None,
        },
        _ => None,
    }
}

/// The literal `arg` is, if it is one: a number (with an optional sign), a
/// single-quoted string, a boolean, or `NULL`.
/// The arguments with every named one written `name => value` (#415): a
/// graph function also takes `name = value` and `name := value`, as DuckDB's
/// table functions and Ursa's `read_*` do. `name = value` parses as a
/// comparison, which no graph function takes as an argument.
fn named_args(args: Vec<FunctionArg>) -> Vec<FunctionArg> {
    let arrow = |name, arg| FunctionArg::Named {
        name,
        arg,
        operator: FunctionArgOperator::RightArrow,
    };
    args.into_iter()
        .map(|arg| match arg {
            FunctionArg::Named {
                name,
                arg,
                operator:
                    FunctionArgOperator::Equals
                    | FunctionArgOperator::Assignment
                    | FunctionArgOperator::RightArrow,
            } => arrow(name, arg),
            FunctionArg::ExprNamed {
                name: ast::Expr::Identifier(name),
                arg,
                operator:
                    FunctionArgOperator::Equals
                    | FunctionArgOperator::Assignment
                    | FunctionArgOperator::RightArrow,
            } => arrow(name, arg),
            FunctionArg::Unnamed(FunctionArgExpr::Expr(ast::Expr::BinaryOp {
                left,
                op: ast::BinaryOperator::Eq,
                right,
            })) if matches!(left.as_ref(), ast::Expr::Identifier(_)) => {
                let ast::Expr::Identifier(name) = *left else {
                    unreachable!("matched above")
                };
                arrow(name, FunctionArgExpr::Expr(*right))
            }
            other => other,
        })
        .collect()
}

/// `args` without `spec`'s optional node values (`values =>`, `attribute =>`,
/// `labels =>`).
fn without_values(
    spec: &FunctionSpec,
    args: Vec<FunctionArg>,
    context: &dyn RelationPlannerContext,
) -> Vec<FunctionArg> {
    args.into_iter()
        .filter(|arg| match arg {
            FunctionArg::Named { name, .. } => {
                !functions::is_node_values(spec, &context.normalize_ident(name.clone()))
            }
            _ => true,
        })
        .collect()
}

/// Whether `args` give `spec` node values: `values =>`, `attribute =>` or
/// `labels =>`, not NULL.
fn gives_values(
    spec: &FunctionSpec,
    args: &[FunctionArg],
    context: &dyn RelationPlannerContext,
) -> bool {
    args.iter().any(|arg| match arg {
        FunctionArg::Named {
            name,
            arg: FunctionArgExpr::Expr(expr),
            operator: FunctionArgOperator::RightArrow,
        } => {
            functions::is_node_values(spec, &context.normalize_ident(name.clone()))
                && !matches!(expr, ast::Expr::Value(v) if v.value == Value::Null)
        }
        _ => false,
    })
}

/// What `arg` is, for "did you mean" (#415).
fn given(arg: &FunctionArgExpr) -> Given {
    if let Some(l) = literal(arg) {
        return Given::of_literal(&l);
    }
    match arg {
        FunctionArgExpr::Expr(ast::Expr::Array(_)) => Given::List,
        FunctionArgExpr::Expr(ast::Expr::Subquery(_)) => Given::Query,
        _ => Given::Expression,
    }
}

/// A list of literals, `[0.0, 1.0]`.
fn list_literal(arg: &FunctionArgExpr) -> Option<Literal> {
    let FunctionArgExpr::Expr(ast::Expr::Array(array)) = arg else {
        return None;
    };
    let items = array.elem.iter();
    items
        .map(|item| literal(&FunctionArgExpr::Expr(item.clone())))
        .collect::<Option<Vec<_>>>()
        .map(Literal::List)
}

fn literal(arg: &FunctionArgExpr) -> Option<Literal> {
    let FunctionArgExpr::Expr(expr) = arg else {
        return None;
    };
    fn number(expr: &ast::Expr) -> Option<String> {
        match expr {
            ast::Expr::Value(v) => match &v.value {
                Value::Number(n, false) => Some(n.to_string()),
                _ => None,
            },
            ast::Expr::UnaryOp {
                op: UnaryOperator::Minus,
                expr,
            } => number(expr).map(|n| match n.strip_prefix('-') {
                Some(positive) => positive.to_string(),
                None => format!("-{n}"),
            }),
            ast::Expr::UnaryOp {
                op: UnaryOperator::Plus,
                expr,
            } => number(expr),
            ast::Expr::Nested(inner) => number(inner),
            _ => None,
        }
    }
    if let Some(n) = number(expr) {
        return Some(Literal::Number(n));
    }
    match expr {
        ast::Expr::Value(v) => match &v.value {
            Value::SingleQuotedString(s) => Some(Literal::String(s.clone())),
            Value::Boolean(b) => Some(Literal::Boolean(*b)),
            Value::Null => Some(Literal::Null),
            _ => None,
        },
        _ => None,
    }
}

impl GraphFunctions {
    /// The table `table`, as a source to plan a scan of.
    ///
    /// DataFusion's SQL planner resolves the tables a statement names before
    /// planning it, and its context provider knows only those; a graph's edge
    /// table is not named in the statement. So it is looked up in the
    /// session's catalogs, where a table or view is held in memory and the
    /// lookup completes at once. A table the catalog would have to open
    /// first (a file path the statement does not name) is reported instead.
    fn table_source(
        &self,
        table: &TableReference,
        context: &dyn RelationPlannerContext,
    ) -> Result<Arc<dyn TableSource>> {
        // A union a pattern in the making searches (URSA-225).
        if let TableReference::Bare { table } = table {
            if let Some(source) = UNIONS.with(|unions| unions.borrow().get(table.as_ref()).cloned())
            {
                return Ok(source);
            }
        }
        let provider = context.context_provider();
        if let Ok(source) = provider.get_table_source(table.clone()) {
            return Ok(source);
        }
        let options = provider.options();
        let resolved = table.clone().resolve(
            &options.catalog.default_catalog,
            &options.catalog.default_schema,
        );
        let not_found = || plan(format!("table '{table}' not found"));
        let schema = self
            .catalogs
            .catalog(&resolved.catalog)
            .and_then(|c| c.schema(&resolved.schema))
            .ok_or_else(not_found)?;
        match schema.table(&resolved.table).now_or_never() {
            Some(Ok(Some(table))) => Ok(provider_as_source(table)),
            Some(Ok(None)) => Err(not_found()),
            Some(Err(e)) => Err(e),
            None => Err(plan(format!(
                "'{table}' must be a table or view in the session (create a view over it)"
            ))),
        }
    }

    /// The graph's edge table: `<graph>.edges`, as the DDL plans it.
    fn edge_table(
        &self,
        graph: &GraphDef,
        context: &dyn RelationPlannerContext,
    ) -> Result<LogicalPlan> {
        let table = graph.edges.table.clone();
        // A file path the graph opened when it was created.
        if self.registry.file_table(&graph.name, &table).is_some() {
            let file = self.read_as(&graph.name, &table, context)?;
            return super::edges_plan_from(graph, file);
        }
        let source = self.read_as(&graph.name, &table, context).map_err(|e| {
            plan(format!(
                "graph '{}': its edge table cannot be read: {}",
                graph.name,
                crate::user_message(&e)
            ))
        })?;
        super::edges_plan_from(graph, source)
    }
}

/// What a `GRAPH_TABLE`'s conditions and `COLUMNS` read and bind (see
/// [`GraphFunctions::analyze`]).
#[derive(Debug, Clone, Default)]
struct Analysis {
    usage: super::pattern::Usage,
    /// Per variable, the conjuncts of the conditions that read it alone.
    alone: BTreeMap<String, Vec<ast::Expr>>,
}

/// Finds the variables and properties an expression reads.
struct Refs<'a> {
    /// The pattern's node and edge variables.
    vars: &'a BTreeSet<String>,
    /// Its path variables.
    paths: &'a BTreeSet<String>,
    normalize: &'a dyn Fn(&ast::Ident) -> String,
    /// How many subqueries deep the visit is.
    depth: usize,
    /// Per variable, the properties read (`None`: all of them).
    reads: BTreeMap<String, Option<BTreeSet<String>>>,
    /// A column is read without its variable.
    opaque: bool,
    /// A subquery reads a variable.
    correlated: bool,
}

impl ast::Visitor for Refs<'_> {
    type Break = ();

    fn pre_visit_query(&mut self, _query: &ast::Query) -> ControlFlow<()> {
        self.depth += 1;
        ControlFlow::Continue(())
    }

    fn post_visit_query(&mut self, _query: &ast::Query) -> ControlFlow<()> {
        self.depth -= 1;
        ControlFlow::Continue(())
    }

    fn pre_visit_expr(&mut self, expr: &ast::Expr) -> ControlFlow<()> {
        let mut read = |var: String, property: Option<String>| {
            if self.depth > 0 {
                self.correlated = true;
            }
            match property {
                Some(p) => merge_read(&mut self.reads, var, Some(BTreeSet::from([p]))),
                None => merge_read(&mut self.reads, var, None),
            }
        };
        match expr {
            ast::Expr::Identifier(ident) => {
                let name = (self.normalize)(ident);
                if self.vars.contains(&name) {
                    read(name, None);
                } else if self.depth == 0 && !self.paths.contains(&name) {
                    self.opaque = true;
                }
            }
            ast::Expr::CompoundIdentifier(parts) => {
                let var = (self.normalize)(&parts[0]);
                if self.vars.contains(&var) {
                    match parts.as_slice() {
                        [_, property] => read(var, Some((self.normalize)(property))),
                        _ => read(var, None),
                    }
                }
            }
            // `count(a.*)`: every property of `a`.
            ast::Expr::Function(f) => {
                if let ast::FunctionArguments::List(list) = &f.args {
                    for arg in &list.args {
                        let (FunctionArg::Unnamed(e) | FunctionArg::Named { arg: e, .. }) = arg
                        else {
                            continue;
                        };
                        if let FunctionArgExpr::QualifiedWildcard(name) = e {
                            match name.0.first().and_then(|p| p.as_ident()) {
                                Some(var) if self.vars.contains(&(self.normalize)(var)) => {
                                    read((self.normalize)(var), None)
                                }
                                _ => self.opaque = true,
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }
}

/// Note that `var` is read: `read`'s properties (`None`: all of them).
fn merge_read(
    reads: &mut BTreeMap<String, Option<BTreeSet<String>>>,
    var: String,
    read: Option<BTreeSet<String>>,
) {
    let entry = reads.entry(var).or_insert_with(|| Some(BTreeSet::new()));
    match (entry.as_mut(), read) {
        (Some(properties), Some(read)) => properties.extend(read),
        (Some(_), None) => *entry = None,
        (None, _) => {}
    }
}

/// The property of `var` that `conjunct` limits to values it names, if it
/// does: `var.p = <literal>`, `var.p IN (<literals>)` or `var.p IN (SELECT …)`.
fn bound_property(
    conjunct: &ast::Expr,
    var: &str,
    normalize: &dyn Fn(&ast::Ident) -> String,
) -> Option<String> {
    let property = |e: &ast::Expr| match e {
        ast::Expr::CompoundIdentifier(parts) if parts.len() == 2 && normalize(&parts[0]) == var => {
            Some(normalize(&parts[1]))
        }
        _ => None,
    };
    match conjunct {
        ast::Expr::BinaryOp {
            left,
            op: ast::BinaryOperator::Eq,
            right,
        } => property(left)
            .filter(|_| is_literal(right))
            .or_else(|| property(right).filter(|_| is_literal(left))),
        ast::Expr::InList {
            expr,
            list,
            negated: false,
        } if !list.is_empty() && list.iter().all(is_literal) => property(expr),
        ast::Expr::InSubquery {
            expr,
            negated: false,
            ..
        } => property(expr),
        ast::Expr::Nested(inner) => bound_property(inner, var, normalize),
        _ => None,
    }
}

/// Whether `expr` is a number or a string, as written.
fn is_literal(expr: &ast::Expr) -> bool {
    match expr {
        ast::Expr::Value(v) => matches!(v.value, Value::Number(..) | Value::SingleQuotedString(_)),
        ast::Expr::UnaryOp {
            op: UnaryOperator::Minus | UnaryOperator::Plus,
            expr,
        } => matches!(expr.as_ref(), ast::Expr::Value(v) if matches!(v.value, Value::Number(..))),
        ast::Expr::Nested(inner) => is_literal(inner),
        _ => false,
    }
}

/// The values the conjuncts on `var` alone name for its key, as the relation
/// `var` of one row per value, the key (of `key_type`) under each of its
/// property `names`: the candidates for its keys. Also which conjunct named
/// them, when it need not be checked again (a subquery). `None` if no
/// conjunct names them.
fn named_keys(
    var: &str,
    key_type: &DataType,
    names: &[String],
    alone: &[ast::Expr],
    context: &mut dyn RelationPlannerContext,
) -> Result<Option<(LogicalPlan, Option<usize>)>> {
    let Some(i) = alone.iter().position(|c| {
        let normalize = |i: &ast::Ident| context.normalize_ident(i.clone());
        bound_property(c, var, &normalize).is_some_and(|p| names.contains(&p))
    }) else {
        return Ok(None);
    };
    let fields: Vec<Field> = names
        .iter()
        .map(|n| Field::new(n, key_type.clone(), true))
        .collect();
    let schema = DFSchema::try_from_qualified_schema(var, &Schema::new(fields))?;
    let mut conjunct = &alone[i];
    while let ast::Expr::Nested(inner) = conjunct {
        conjunct = inner;
    }
    let mut literal = |e: &ast::Expr| context.sql_to_expr(e.clone(), &schema);
    let (values, skip) = match conjunct {
        ast::Expr::BinaryOp { left, right, .. } => {
            let value = if is_literal(right) { right } else { left };
            let row = vec![literal(value)?];
            (LogicalPlanBuilder::values(vec![row])?.build()?, None)
        }
        ast::Expr::InList { list, .. } => {
            let rows = list
                .iter()
                .map(|e| Ok(vec![literal(e)?]))
                .collect::<Result<Vec<_>>>()?;
            (LogicalPlanBuilder::values(rows)?.build()?, None)
        }
        ast::Expr::InSubquery { .. } => match literal(conjunct)? {
            Expr::InSubquery(s) if s.subquery.outer_ref_columns.is_empty() => {
                (s.subquery.subquery.as_ref().clone(), Some(i))
            }
            _ => return Ok(None),
        },
        _ => return Ok(None),
    };
    let value = Expr::Column(Column::from(values.schema().qualified_field(0)));
    let value = Expr::TryCast(datafusion::logical_expr::TryCast::new(
        Box::new(value),
        key_type.clone(),
    ));
    let keys = LogicalPlanBuilder::from(values)
        .project(names.iter().map(|n| value.clone().alias(n)))?
        .alias(var)?
        .build()?;
    Ok(Some((keys, skip)))
}

/// Whether reading `source` reads only files, literal rows or nothing: what a
/// graph index can be kept for between queries (see
/// [`super::index::fingerprint`]).
fn reads_only_files(source: &Arc<dyn TableSource>) -> bool {
    let Ok(provider) = source_as_provider(source) else {
        return false;
    };
    if provider.downcast_ref::<ListingTable>().is_some()
        || provider
            .downcast_ref::<crate::hive::HiveFileTable>()
            .is_some()
    {
        return true;
    }
    match provider.downcast_ref::<ViewTable>() {
        Some(view) => plan_reads_only_files(view.logical_plan()),
        None => false,
    }
}

fn plan_reads_only_files(plan: &LogicalPlan) -> bool {
    let mut files = true;
    let _ = plan.apply_with_subqueries(|node| {
        let stable = !node.expressions().iter().any(|e| e.is_volatile())
            && match node {
                LogicalPlan::TableScan(scan) => reads_only_files(&scan.source),
                _ => true,
            };
        if !stable {
            files = false;
            return Ok(TreeNodeRecursion::Stop);
        }
        Ok(TreeNodeRecursion::Continue)
    });
    files
}

/// `plan` with its repeated column names made unique, as a `UNION ALL`
/// names them: `id`, `id_1`, `id_2`.
fn renamed_repeats(plan: LogicalPlan) -> Result<LogicalPlan> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut renamed = false;
    let projection: Vec<Expr> = plan
        .schema()
        .iter()
        .map(|(q, f)| {
            let column = Expr::Column(Column::new(q.cloned(), f.name()));
            match counts.get_mut(f.name()) {
                Some(count) => {
                    *count += 1;
                    renamed = true;
                    column.alias(format!("{}_{count}", f.name()))
                }
                None => {
                    counts.insert(f.name().clone(), 0);
                    column
                }
            }
        })
        .collect();
    match renamed {
        true => LogicalPlanBuilder::from(plan).project(projection)?.build(),
        false => Ok(plan),
    }
}

/// The plans of a match's combinations of element tables (#412), as one
/// `UNION ALL`: each column under the first plan's name, and cast to the
/// type its values have in every plan.
/// Per column of the plans of a match's combinations of element tables, the
/// field metadata they all give it: what is true of the column in every
/// combination (a column a combination does not mark says nothing).
fn common_marks(plans: &[LogicalPlan]) -> Vec<BTreeMap<String, String>> {
    let width = plans.iter().map(|p| p.schema().fields().len()).min();
    (0..width.unwrap_or(0))
        .map(|i| {
            let mut marks: Option<BTreeMap<String, String>> = None;
            for p in plans {
                let field = p.schema().field(i);
                let these: BTreeMap<String, String> = field
                    .metadata()
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                marks = Some(match marks {
                    None => these,
                    Some(mut m) => {
                        m.retain(|k, v| these.get(k) == Some(v));
                        m
                    }
                });
            }
            marks.unwrap_or_default()
        })
        .collect()
}

/// The column a `MATCHNUM()` item of `COLUMNS` is planned as, before the
/// matches are numbered ([`match_numbers`]): the name its number takes
/// follows the prefix.
const MATCH_NUMBER: &str = "__ursa_matchnum ";

/// Whether `expr` is a call of `MATCHNUM`.
fn is_match_number(expr: &ast::Expr) -> bool {
    matches!(expr, ast::Expr::Function(f)
        if f.name.0.len() == 1
            && f.name.0[0]
                .as_ident()
                .is_some_and(|i| i.value.eq_ignore_ascii_case("matchnum")))
}

/// An error if `MATCHNUM` is called anywhere in `node`.
fn no_match_number<V: Visit>(node: &V) -> Result<()> {
    let flow = ast::visit_expressions(node, |expr: &ast::Expr| match is_match_number(expr) {
        true => ControlFlow::Break(()),
        false => ControlFlow::Continue(()),
    });
    match flow {
        ControlFlow::Break(()) => Err(plan(
            "in GRAPH_TABLE: MATCHNUM() numbers the matches, so it is a column of its own, as \
             COLUMNS (MATCHNUM() AS n, a.id); to compute with the number or filter on it, do \
             so in the query around GRAPH_TABLE"
                .to_string(),
        )),
        ControlFlow::Continue(()) => Ok(()),
    }
}

/// `MATCHNUM()` (SQL/PGQ's G803) as an item of `COLUMNS`: a placeholder that
/// [`match_numbers`] replaces with the match's number once the whole pattern
/// is planned, since a pattern can be several plans under a `UNION ALL`. It
/// is named as written, `matchnum()`, unless it has an alias.
fn match_number(item: &mut ast::SelectItem) -> Result<()> {
    let name = match item {
        ast::SelectItem::UnnamedExpr(expr) if is_match_number(expr) => "matchnum()".to_string(),
        ast::SelectItem::ExprWithAlias { expr, alias } if is_match_number(expr) => {
            match alias.quote_style {
                Some(_) => alias.value.clone(),
                None => alias.value.to_lowercase(),
            }
        }
        _ => return no_match_number(item),
    };
    let (ast::SelectItem::UnnamedExpr(call) | ast::SelectItem::ExprWithAlias { expr: call, .. }) =
        &*item
    else {
        unreachable!("matched above")
    };
    if let ast::Expr::Function(f) = call {
        let bare = match &f.args {
            FunctionArguments::List(list) => list.args.is_empty() && list.clauses.is_empty(),
            FunctionArguments::None => true,
            FunctionArguments::Subquery(_) => false,
        };
        if !bare || f.over.is_some() || f.filter.is_some() {
            return Err(plan(format!(
                "in GRAPH_TABLE: MATCHNUM() takes no argument and no OVER; got {call}"
            )));
        }
    }
    *item = ast::SelectItem::ExprWithAlias {
        expr: parse_sql_expr("CAST(0 AS BIGINT)")?,
        alias: ast::Ident::with_quote('"', format!("{MATCH_NUMBER}{name}")),
    };
    Ok(())
}

/// `plan`, the matches of a whole pattern, with each `MATCHNUM()` column the
/// number of its row: 1, 2, … in the order the rows come, as DuckPGQ numbers
/// them (the standard leaves the numbers to the implementation). A pattern
/// without `MATCHNUM()` is returned as it is.
fn match_numbers(plan: LogicalPlan) -> Result<LogicalPlan> {
    let numbered = |name: &str| name.strip_prefix(MATCH_NUMBER).map(str::to_string);
    if !plan
        .schema()
        .fields()
        .iter()
        .any(|f| numbered(f.name()).is_some())
    {
        return Ok(plan);
    }
    const NUMBER: &str = "__ursa_matchnum";
    let number = datafusion::functions_window::expr_fn::row_number().alias(NUMBER);
    let columns: Vec<Expr> = plan
        .schema()
        .iter()
        .map(|(qualifier, field)| match numbered(field.name()) {
            Some(name) => {
                cast(Expr::Column(Column::from_name(NUMBER)), DataType::Int64).alias(name)
            }
            None => Expr::Column(Column::new(qualifier.cloned(), field.name())),
        })
        .collect();
    LogicalPlanBuilder::from(plan)
        .window(vec![number])?
        .project(columns)?
        .build()
}

fn union_combinations(plans: Vec<LogicalPlan>) -> Result<LogicalPlan> {
    let plans = plans
        .into_iter()
        .map(renamed_repeats)
        .collect::<Result<Vec<_>>>()?;
    let first = plans[0].schema().clone();
    let width = first.fields().len();
    if plans.iter().any(|p| p.schema().fields().len() != width) {
        return Err(plan(
            "in GRAPH_TABLE: the pattern's combinations of element tables return different numbers of columns; list the columns to return, or give the variables labels (#412)"
                .to_string(),
        ));
    }
    let mut types = Vec::with_capacity(width);
    for i in 0..width {
        let mut common = first.field(i).data_type().clone();
        for p in &plans[1..] {
            let t = p.schema().field(i).data_type();
            common = super::pattern::common_type(&common, t).ok_or_else(|| {
                plan(format!(
                    "in GRAPH_TABLE: column '{}' is {} for one combination of the pattern's element tables and {t} for another, which do not mix; give the variables labels, or cast the column (#412)",
                    first.field(i).name(),
                    first.field(i).data_type()
                ))
            })?;
        }
        types.push(common);
    }
    let mut union: Option<LogicalPlanBuilder> = None;
    for p in plans {
        let same = p
            .schema()
            .fields()
            .iter()
            .zip(&types)
            .all(|(f, t)| f.data_type() == t);
        let p = match same {
            true => p,
            false => {
                let projection: Vec<Expr> = p
                    .schema()
                    .iter()
                    .zip(&types)
                    .map(|((q, f), t)| {
                        let column = Expr::Column(Column::new(q.cloned(), f.name()));
                        match f.data_type() == t {
                            true => column,
                            // The cast keeps what the column says.
                            false => {
                                let cast = cast(column, t.clone()).alias(f.name());
                                match f.metadata().is_empty() {
                                    true => cast,
                                    false => provenance::marked(
                                        cast,
                                        f.metadata()
                                            .iter()
                                            .map(|(k, v)| (k.clone(), v.clone()))
                                            .collect(),
                                    ),
                                }
                            }
                        }
                    })
                    .collect();
                LogicalPlanBuilder::from(p).project(projection)?.build()?
            }
        };
        union = Some(match union {
            None => LogicalPlanBuilder::from(p),
            Some(u) => u.union(p)?,
        });
    }
    union.expect("two plans or more").build()
}

/// The pattern's edges for `ursa.pattern`: the same in every combination of
/// element tables but for their tables, which are listed as `a|b` when they
/// differ (#412).
fn provenance_edges(combinations: &[super::pattern::Lowered]) -> Vec<provenance::PatternEdge> {
    let mut edges = combinations[0].edges.clone();
    for (i, edge) in edges.iter_mut().enumerate() {
        let mut labels: Vec<&str> = Vec::new();
        for c in combinations {
            let label = c.edges[i].label.as_str();
            if !labels.contains(&label) {
                labels.push(label);
            }
        }
        edge.label = labels.join("|");
    }
    edges
}

/// `e`, said in the pattern's terms when it is a property a variable does
/// not have: "node 'a' has no property 's'; its properties are …", rather
/// than DataFusion's, which names Ursa's internal relations (#325).
/// The refusal of reading edge `var`'s properties when it stands for several
/// edges: it is quantified, or the edge of a path searched as a whole (#413).
fn several_edges(pattern: &super::pattern::Pattern, var: &str) -> Option<DataFusionError> {
    use super::pattern::{Element, Mode, Selector};
    for path in &pattern.paths {
        let whole = path.var.is_some() || path.selector != Selector::All || path.mode != Mode::Walk;
        for element in &path.elements {
            let Element::Edge(spec, _, quantifier) = element else {
                continue;
            };
            if spec.var.as_deref() != Some(var) {
                continue;
            }
            if quantifier.is_some() {
                return Some(plan(format!(
                    "in GRAPH_TABLE: edge '{var}' is quantified, so it stands for several edges; use an aggregate in COLUMNS, as sum({var}.amount), or edges(p)"
                )));
            }
            if whole {
                return Some(plan(format!(
                    "in GRAPH_TABLE: edge '{var}' is the edge of a searched path (one with a path variable, a selector or a path mode), so its properties are not read yet; use edges(p)"
                )));
            }
        }
    }
    None
}

fn explain_field_error(
    e: DataFusionError,
    pattern: &super::pattern::Pattern,
    base: &LogicalPlan,
) -> DataFusionError {
    use super::pattern::Element;
    fn schema_error(e: &DataFusionError) -> Option<&SchemaError> {
        match e {
            DataFusionError::SchemaError(error, _) => Some(error.as_ref()),
            DataFusionError::Diagnostic(_, e) | DataFusionError::Context(_, e) => schema_error(e),
            DataFusionError::Collection(errors) => errors.iter().find_map(schema_error),
            _ => None,
        }
    }
    let Some(SchemaError::FieldNotFound { field, .. }) = schema_error(&e) else {
        return e;
    };
    let mut nodes = BTreeSet::new();
    let mut edges = BTreeSet::new();
    let mut path_vars = BTreeSet::new();
    let mut unnamed_edge = false;
    for path in &pattern.paths {
        path_vars.extend(path.var.clone());
        for element in &path.elements {
            match element {
                Element::Node(spec) => nodes.extend(spec.var.clone()),
                Element::Edge(spec, ..) => match &spec.var {
                    Some(var) => {
                        edges.insert(var.clone());
                    }
                    None => unnamed_edge = true,
                },
            }
        }
    }
    // The properties of `var` that the pattern can read, sorted.
    let properties_of = |var: &str| -> Vec<&str> {
        let mut properties: Vec<&str> = base
            .schema()
            .iter()
            .filter(|(q, _)| q.is_some_and(|q| q.table() == var))
            .map(|(_, f)| f.name().as_str())
            .filter(|name| ![WEIGHTED_SOURCE, WEIGHTED_DESTINATION].contains(name))
            .collect();
        properties.sort();
        properties.dedup();
        properties
    };
    let name = field.name();
    let Some(var) = field.relation.as_ref().map(|r| r.table().to_string()) else {
        // A variable on its own, as `COLUMNS (p)`: it is not a value (#388).
        if path_vars.contains(name) {
            return plan(format!(
                "in GRAPH_TABLE: '{name}' is a path variable, and a path cannot be a column; use path_length({name}), vertices({name}), edges({name}) or element_id({name})"
            ));
        }
        let element = if nodes.contains(name) {
            Some(("node", "its key"))
        } else if edges.contains(name) {
            Some(("edge", "its row in the edge table"))
        } else {
            None
        };
        if let Some((kind, id)) = element {
            let example = properties_of(name)
                .first()
                .map_or(String::new(), |p| format!(", as {name}.{p}"));
            return plan(format!(
                "in GRAPH_TABLE: '{name}' is {} {kind} variable, and {} {kind} cannot be a column; name one of its properties{example}, or use element_id({name}) for {id}",
                if kind == "edge" { "an" } else { "a" },
                if kind == "edge" { "an" } else { "a" },
            ));
        }
        let mut vars: Vec<&String> = nodes.iter().chain(&edges).collect();
        vars.sort();
        return plan(format!(
            "in GRAPH_TABLE: '{name}' needs its variable, as {}.{name}",
            vars.first().map(|v| v.as_str()).unwrap_or("a")
        ));
    };
    let kind = if nodes.contains(&var) {
        "node"
    } else if edges.contains(&var) {
        // Its properties are in reach of its own condition alone.
        let refusal = several_edges(pattern, &var);
        if let Some(refusal) = refusal.filter(|_| properties_of(&var).is_empty()) {
            return refusal;
        }
        "edge"
    } else {
        let vars: Vec<&String> = nodes.iter().chain(&edges).collect();
        return plan(format!(
            "in GRAPH_TABLE: '{var}' is not a variable of the pattern; its variables are {}. \
             To read a table before it in the FROM, write LATERAL GRAPH_TABLE (…)",
            vars.iter()
                .map(|v| v.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    };
    let properties = properties_of(&var);
    let mut message = format!(
        "in GRAPH_TABLE: {kind} '{var}' has no property '{name}'; its properties are {}",
        if properties.is_empty() {
            "none".to_string()
        } else {
            properties.join(", ")
        }
    );
    if kind == "node" && unnamed_edge {
        message.push_str(&format!(
            ". To read an edge's columns, name the edge, as -[e]->, and write e.{name}"
        ));
    }
    plan(message)
}
