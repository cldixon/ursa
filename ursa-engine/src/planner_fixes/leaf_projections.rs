//! A field of a struct is not read through a projection that gives its
//! column a new value under the same name (URSA-143).
//!
//! DataFusion's `push_down_leaf_projections` moves cheap expressions, such
//! as a struct's field `s['x']`, towards the table, so that a Parquet file
//! reads only that field. Below a projection, an expression must be written
//! in the projection's own inputs. The rule does that where it merges into
//! the projection; where it reaches one as it reaches any other node (right
//! below a projection that has more than field accesses and plain columns,
//! or below a subquery's alias) it only checks that the input has a column of
//! each name the expression reads. A projection that redefines a column
//! under its name passes that check with the wrong column:
//!
//! ```sql
//! SELECT id['x'], n FROM (SELECT named_struct('x', id) AS id, n FROM t) WHERE n < 2;
//! -- Cannot access field at argument 1: type Utf8 is not Struct, Map, or Null
//! ```
//!
//! and the projection is then lost from the plan, so its other columns come
//! back as the table's. The id of a node whose key has several columns is
//! such a column: a struct computed from a column called `id`.
//!
//! [`PushDownLeafProjections`] takes the rule's place, under its name, and
//! leaves a projection where it is when a projection below it redefines a
//! column of its input. The fields are then read where they are written,
//! which is what happened before the rule existed (DataFusion 53).

use std::sync::Arc;

use datafusion::common::tree_node::{Transformed, TreeNode};
use datafusion::error::Result;
use datafusion::logical_expr::{Expr, LogicalPlan};
use datafusion::optimizer::{ApplyOrder, OptimizerConfig, OptimizerRule};

/// The name of DataFusion's rule, and of this one.
pub(super) const NAME: &str = "push_down_leaf_projections";

/// DataFusion's rule, except above a projection that redefines a column.
#[derive(Debug)]
pub(super) struct PushDownLeafProjections(pub(super) Arc<dyn OptimizerRule + Send + Sync>);

impl OptimizerRule for PushDownLeafProjections {
    fn name(&self) -> &str {
        NAME
    }

    fn apply_order(&self) -> Option<ApplyOrder> {
        self.0.apply_order()
    }

    fn supports_rewrite(&self) -> bool {
        true
    }

    fn rewrite(
        &self,
        plan: LogicalPlan,
        config: &dyn OptimizerConfig,
    ) -> Result<Transformed<LogicalPlan>> {
        // The rule rewrites projections only, and what it moves goes down
        // through the nodes below one.
        if let LogicalPlan::Projection(projection) = &plan {
            if projection
                .input
                .exists(|node| Ok(redefines_a_column(node)))?
            {
                return Ok(Transformed::no(plan));
            }
        }
        self.0.rewrite(plan, config)
    }
}

/// Whether `plan` is a projection one of whose columns has the name of a
/// column of its input and is not that column.
fn redefines_a_column(plan: &LogicalPlan) -> bool {
    let LogicalPlan::Projection(projection) = plan else {
        return false;
    };
    let input = projection.input.schema();
    projection
        .expr
        .iter()
        .zip(projection.schema.fields())
        .any(|(expr, field)| {
            let itself = matches!(expr, Expr::Column(c) if c.name() == field.name());
            !itself && input.fields().iter().any(|f| f.name() == field.name())
        })
}
