//! The logical node of a reference to a shared CTE.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering as Atomic};
use std::sync::Arc;

use datafusion::common::config::ConfigOptions;
use datafusion::common::tree_node::{Transformed, TransformedResult, TreeNodeRecursion};
use datafusion::common::DFSchemaRef;
use datafusion::error::{DataFusionError, Result};
use datafusion::logical_expr::{Expr, Extension, LogicalPlan, UserDefinedLogicalNodeCore};
use datafusion::optimizer::AnalyzerRule;

use crate::graph::GraphApplyNode;

/// One reference to a CTE that is evaluated once (see the module docs).
#[derive(Debug, Clone)]
pub struct SharedCte {
    /// Which CTE: the same for every reference to it, in one query.
    pub(super) id: u64,
    /// The CTE's name.
    pub(super) name: String,
    pub(super) input: Arc<LogicalPlan>,
    /// The columns, those of the CTE that its readers use.
    pub(super) schema: DFSchemaRef,
    /// Whether the input is hidden from the optimizer ([`Seal`]).
    pub(super) sealed: bool,
    /// How many references there are, once the query is optimized.
    pub(super) readers: usize,
    /// Whether this is the reference `EXPLAIN` draws the CTE's plan under.
    pub(super) shown: bool,
}

impl SharedCte {
    /// The first reference to a CTE of `input`: its copies are the others.
    pub(super) fn new(name: String, input: Arc<LogicalPlan>) -> Self {
        Self {
            id: next_id(),
            name,
            schema: Arc::clone(input.schema()),
            input,
            sealed: false,
            readers: 0,
            shown: false,
        }
    }

    /// The node `plan` is, if it is one.
    pub(super) fn of(plan: &LogicalPlan) -> Option<&Self> {
        match plan {
            LogicalPlan::Extension(Extension { node }) => node.as_any().downcast_ref(),
            _ => None,
        }
    }

    pub(super) fn into_plan(self) -> LogicalPlan {
        LogicalPlan::Extension(Extension {
            node: Arc::new(self),
        })
    }
}

fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Atomic::Relaxed)
}

impl SharedCte {
    fn key(&self) -> (u64, bool, usize, bool) {
        (self.id, self.sealed, self.readers, self.shown)
    }
}

impl PartialEq for SharedCte {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key() && self.schema == other.schema && self.input == other.input
    }
}

impl Eq for SharedCte {}

impl Hash for SharedCte {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

impl PartialOrd for SharedCte {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        match self.key().cmp(&other.key()) {
            Ordering::Equal => self.input.partial_cmp(&other.input),
            unequal => Some(unequal),
        }
    }
}

impl UserDefinedLogicalNodeCore for SharedCte {
    fn name(&self) -> &str {
        "SharedCte"
    }

    fn inputs(&self) -> Vec<&LogicalPlan> {
        if self.sealed {
            Vec::new()
        } else {
            vec![self.input.as_ref()]
        }
    }

    fn schema(&self) -> &DFSchemaRef {
        &self.schema
    }

    fn expressions(&self) -> Vec<Expr> {
        Vec::new()
    }

    fn fmt_for_explain(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "SharedCte: {}", self.name)
    }

    fn with_exprs_and_inputs(&self, exprs: Vec<Expr>, inputs: Vec<LogicalPlan>) -> Result<Self> {
        let expected = usize::from(!self.sealed);
        if !exprs.is_empty() || inputs.len() != expected {
            return Err(DataFusionError::Internal(format!(
                "SharedCte takes no expressions and {expected} inputs"
            )));
        }
        let mut node = self.clone();
        if let Some(input) = inputs.into_iter().next() {
            node.schema = Arc::clone(input.schema());
            node.input = Arc::new(input);
        }
        Ok(node)
    }

    /// Before it is sealed, no filter on it moves below, either.
    fn prevent_predicate_push_down_columns(&self) -> std::collections::HashSet<String> {
        let fields = self.schema.fields().iter();
        fields.map(|f| f.name().clone()).collect()
    }
}

/// Whether `plan` is a reference to a shared CTE.
pub(crate) fn is_shared(plan: &LogicalPlan) -> bool {
    SharedCte::of(plan).is_some()
}

/// Whether `plan`, a subquery in it or the graph call it makes for each row
/// of a `LATERAL` join reads a shared CTE.
pub(crate) fn holds_shared(plan: &LogicalPlan) -> bool {
    let mut found = false;
    let _ = plan.apply_with_subqueries(|node| {
        found = SharedCte::of(node).is_some()
            || GraphApplyNode::of(node).is_some_and(|apply| holds_shared(&apply.template));
        Ok(if found {
            TreeNodeRecursion::Stop
        } else {
            TreeNodeRecursion::Continue
        })
    });
    found
}

/// `plan`, a view's as one reference to the view gives it, with ids of its
/// own for its shared CTEs: two references to a view are two tables.
pub(crate) fn freshened(plan: LogicalPlan) -> Result<LogicalPlan> {
    if !holds_shared(&plan) {
        return Ok(plan);
    }
    renumbered(plan, &mut HashMap::new())
}

fn renumbered(plan: LogicalPlan, ids: &mut HashMap<u64, u64>) -> Result<LogicalPlan> {
    plan.transform_down_with_subqueries(|node| {
        if let Some(apply) = GraphApplyNode::of(&node) {
            let mut apply = apply.clone();
            apply.template = Arc::new(renumbered(apply.template.as_ref().clone(), ids)?);
            let node = Arc::new(apply);
            return Ok(Transformed::yes(LogicalPlan::Extension(Extension { node })));
        }
        let Some(shared) = SharedCte::of(&node) else {
            return Ok(Transformed::no(node));
        };
        let mut shared = shared.clone();
        shared.id = *ids.entry(shared.id).or_insert_with(next_id);
        shared.input = Arc::new(renumbered(shared.input.as_ref().clone(), ids)?);
        Ok(Transformed::new(
            shared.into_plan(),
            true,
            TreeNodeRecursion::Jump,
        ))
    })
    .data()
}

/// The analyzer rule, run last, that hides each shared CTE's plan from the
/// optimizer. Every reference is given the plan of the first.
#[derive(Debug)]
pub(crate) struct Seal;

impl AnalyzerRule for Seal {
    fn analyze(&self, plan: LogicalPlan, _config: &ConfigOptions) -> Result<LogicalPlan> {
        sealed(plan)
    }

    fn name(&self) -> &str {
        "ursa_seal_shared_ctes"
    }
}

pub(super) fn sealed(plan: LogicalPlan) -> Result<LogicalPlan> {
    if !holds_shared(&plan) {
        return Ok(plan);
    }
    seal(plan, &mut HashMap::new())
}

fn seal(plan: LogicalPlan, inputs: &mut HashMap<u64, Arc<LogicalPlan>>) -> Result<LogicalPlan> {
    plan.transform_down_with_subqueries(|node| {
        let Some(shared) = SharedCte::of(&node).filter(|shared| !shared.sealed) else {
            return Ok(Transformed::no(node));
        };
        let mut shared = shared.clone();
        let input = match inputs.get(&shared.id) {
            Some(input) => Arc::clone(input),
            None => {
                let input = Arc::new(seal(shared.input.as_ref().clone(), inputs)?);
                inputs.insert(shared.id, Arc::clone(&input));
                input
            }
        };
        // Every copy is analyzed alike. Should one ever come out with other
        // types, the query around it was planned for those.
        if input.schema().as_arrow() != shared.schema.as_arrow() {
            return Err(DataFusionError::Internal(format!(
                "the references to the common table expression {} were given different columns",
                shared.name
            )));
        }
        shared.input = input;
        shared.sealed = true;
        Ok(Transformed::new(
            shared.into_plan(),
            true,
            TreeNodeRecursion::Jump,
        ))
    })
    .data()
}
