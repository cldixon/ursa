//! The graph generators in SQL (URSA-194): `erdos_renyi`, `barabasi_albert`,
//! `watts_strogatz`, `rmat` and `stochastic_block_model`.
//!
//! A generator takes no graph. It returns the edges of a random one, `(src,
//! dst)` rows with nodes `0..n`, for a table or a view that a property graph
//! is then defined over:
//!
//! ```sql
//! CREATE TABLE e AS SELECT * FROM erdos_renyi(n => 1000, p => 0.01, seed => 1);
//! CREATE PROPERTY GRAPH g
//!   EDGE TABLES (e SOURCE KEY (src) DESTINATION KEY (dst));
//! ```
//!
//! A generator is specified as a traversal is, by a [`TraversalSpec`], so its
//! parameters are checked, listed and explained by the same code, but in a list
//! of its own ([`GENERATORS`]): nothing that walks the traversals expects one
//! without a graph. The relation planner turns a call into a scan of a
//! streaming table named after the call, `erdos_renyi(n => 1000, …, seed => 1)`,
//! so no plan node, optimizer rule or planner is new.
//!
//! The rows come in a fixed order, as one partition. Their blocks are computed
//! in parallel a few at a time as they are read (`ursa_core::algo::EdgeBlocks`),
//! so a `LIMIT` stops early and only the models that need their whole past
//! (Barabási-Albert, Watts-Strogatz and G(n, m)) hold it, counted against the
//! session's memory limit.
//!
//! `seed => NULL` draws a seed when the statement is planned, not when it runs
//! ([`drawn_seed`]). So `EXPLAIN` shows the seed used, and every read of one
//! view, as each algorithm over a graph makes, sees the same edges.

use std::hash::{BuildHasher, RandomState};
use std::ops::Range as Blocks;
use std::sync::{Arc, LazyLock};

use datafusion::arrow::array::Int64Array;
use datafusion::arrow::datatypes::{DataType, Field, Schema, SchemaRef};
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::catalog::streaming::StreamingTable;
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::memory_pool::{MemoryConsumer, MemoryReservation};
use datafusion::execution::TaskContext;
use datafusion::physical_plan::stream::RecordBatchStreamAdapter;
use datafusion::physical_plan::streaming::PartitionStream;
use datafusion::physical_plan::SendableRecordBatchStream;
use futures::TryStreamExt;
use ursa_core::algo::{pairs, EdgeBlocks, EdgeModel, OutOfMemory, Rmat};
use ursa_core::catalog::{ParamType, Range, Value};

use super::functions::{plan, sql_value, Literal};
use super::traversal::{
    check, missing_param, out, param, OutputType, TraversalOutput, TraversalParam,
    TraversalParamType, TraversalSpec,
};

const OUTPUTS: &[TraversalOutput] = &[
    out("src", OutputType::Int64, None),
    out("dst", OutputType::Int64, None),
];

const COUNT: TraversalParamType = TraversalParamType::Param(ParamType::Count);
const FLOAT: TraversalParamType = TraversalParamType::Param(ParamType::Float);
const PROBABILITY: Range = Range::between(0.0, 1.0);

const N: TraversalParam = param(
    "n",
    COUNT,
    None,
    "How many nodes: their ids are 0 to n - 1.",
);

const SEED: TraversalParam = param(
    "seed",
    TraversalParamType::Param(ParamType::Seed),
    Some(Value::Null),
    "Seed of the random draws: one seed gives the same edges in the same order on any number of \
     threads. Null draws a new seed each time the statement is planned, which EXPLAIN shows.",
);

/// The generators, in the order `ursa_functions()` lists them.
pub static GENERATORS: &[TraversalSpec] = &[
    TraversalSpec {
        name: "erdos_renyi",
        summary: "The edges of a random graph where every pair of nodes is as likely to be \
                  joined: with p, each pair is an edge with that probability (G(n, p)); with m, \
                  exactly m of the pairs are, every such set as likely (G(n, m)). Give one of \
                  the two. No self-loops or repeated edges. Undirected unless directed => true: \
                  one row per edge, src below dst. Time grows with the edges, not the pairs.",
        networkx: Some(
            "nx.fast_gnp_random_graph(n, p, seed, directed) and nx.gnm_random_graph(n, m, seed, \
             directed): the same model, other draws",
        ),
        params: &[
            N,
            param(
                "p",
                TraversalParamType::Param(ParamType::OptionalFloat),
                Some(Value::Null),
                "The probability of each edge. Give this or m.",
            )
            .within(PROBABILITY),
            param(
                "m",
                TraversalParamType::Param(ParamType::OptionalCount),
                Some(Value::Null),
                "How many edges. Give this or p.",
            ),
            param(
                "directed",
                TraversalParamType::Param(ParamType::Bool),
                Some(Value::Bool(false)),
                "Draw from the ordered pairs: an edge each way is two edges.",
            ),
            SEED,
        ],
        outputs: OUTPUTS,
        strict_ids: true,
    },
    TraversalSpec {
        name: "barabasi_albert",
        summary: "The edges of a random graph with a few hubs and many nodes of low degree, \
                  grown by preferential attachment: nodes 0 to m start as a star around node 0, \
                  then each further node joins m different earlier ones, a node with twice the \
                  edges being twice as likely to be chosen. m * (n - m) undirected edges, one \
                  row each: src is the new node and dst the one it joined (in the star, src is \
                  0). Connected, with no self-loops or repeated edges.",
        networkx: Some("nx.barabasi_albert_graph(n, m, seed): the same model, other draws"),
        params: &[
            N,
            param(
                "m",
                COUNT,
                None,
                "How many edges each new node brings; below n.",
            )
            .within(Range::at_least(1.0)),
            SEED,
        ],
        outputs: OUTPUTS,
        strict_ids: true,
    },
    TraversalSpec {
        name: "watts_strogatz",
        summary: "The edges of a small-world graph: a ring where each node is joined to its k \
                  nearest neighbours (k - 1 if k is odd), then each edge is, with probability \
                  p, moved to a random node at its far end. p => 0 is the ring, highly clustered \
                  with long paths; a small p keeps the clustering and shortens the paths; p => 1 \
                  is close to a random graph. n * floor(k / 2) undirected edges, one row each, \
                  with no self-loops or repeated edges. k => n gives the complete graph.",
        networkx: Some("nx.watts_strogatz_graph(n, k, p, seed): the same model, other draws"),
        params: &[
            N,
            param(
                "k",
                COUNT,
                None,
                "How many nearest neighbours each node starts joined to, half on each side; at \
                 most n.",
            ),
            param("p", FLOAT, None, "The probability that an edge is moved.").within(PROBABILITY),
            SEED,
        ],
        outputs: OUTPUTS,
        strict_ids: true,
    },
    TraversalSpec {
        name: "rmat",
        summary: "The edges of an R-MAT (Kronecker) graph, Graph500's benchmark graph: 2^scale \
                  nodes and edge_factor * 2^scale directed edges with heavily skewed degrees. \
                  Each edge picks one quadrant of the adjacency matrix with probability a, b, c \
                  or the rest, then a quadrant of that, scale times. As in Graph500, repeated \
                  edges and self-loops are kept, and many nodes have no edge. Ids are not \
                  shuffled: low ids are the hubs.",
        networkx: None,
        params: &[
            param(
                "scale",
                COUNT,
                None,
                "The base-2 logarithm of the number of nodes.",
            )
            .within(Range::between(1.0, 32.0)),
            param(
                "edge_factor",
                COUNT,
                Some(Value::UInt(16)),
                "Edges per node, repeats included.",
            )
            .within(Range::at_least(1.0)),
            param(
                "a",
                FLOAT,
                Some(Value::Float(0.57)),
                "The probability that both ends fall in the lower half of the ids.",
            )
            .within(PROBABILITY),
            param(
                "b",
                FLOAT,
                Some(Value::Float(0.19)),
                "The probability that src falls in the lower half and dst in the upper.",
            )
            .within(PROBABILITY),
            param(
                "c",
                FLOAT,
                Some(Value::Float(0.19)),
                "The probability that src falls in the upper half and dst in the lower. What a, \
                 b and c leave of 1 is for both in the upper.",
            )
            .within(PROBABILITY),
            SEED,
        ],
        outputs: OUTPUTS,
        strict_ids: true,
    },
    TraversalSpec {
        name: "stochastic_block_model",
        summary: "The edges of a random graph with known communities (the planted partition \
                  model): blocks of nodes of the given sizes, each pair an edge with probability \
                  p_in inside a block and p_out between two. Ids go block by block: with sizes \
                  => [100, 50], nodes 0 to 99 are the first block and 100 to 149 the second. \
                  Undirected, one row per edge, src below dst, with no self-loops or repeated \
                  edges.",
        networkx: Some(
            "nx.stochastic_block_model(sizes, P, seed=seed), P being p_in on the diagonal and \
             p_out elsewhere: the same model, other draws",
        ),
        params: &[
            param(
                "sizes",
                TraversalParamType::Integers,
                None,
                "How many nodes each block has: a list, such as [100, 100, 50].",
            ),
            param(
                "p_in",
                FLOAT,
                None,
                "The probability of an edge between two nodes of one block.",
            )
            .within(PROBABILITY),
            param(
                "p_out",
                FLOAT,
                None,
                "The probability of an edge between nodes of different blocks.",
            )
            .within(PROBABILITY),
            SEED,
        ],
        outputs: OUTPUTS,
        strict_ids: true,
    },
];

/// The generator called `name`.
pub fn lookup(name: &str) -> Option<&'static TraversalSpec> {
    GENERATORS.iter().find(|g| g.name == name)
}

/// A seed for a call that gave none: any number below 2^32, short enough to
/// copy from `EXPLAIN` into the next call.
pub(crate) fn drawn_seed() -> u64 {
    // The standard library's hash keys are the operating system's randomness;
    // no crate here brings another source. They differ from one to the next.
    // (In the browser build they start from a constant, so there the seeds
    // drawn differ within a session but may repeat when the page is loaded
    // again.)
    RandomState::new().hash_one(0u8) & 0xFFFF_FFFF
}

/// One argument of a call.
#[derive(Debug, Clone)]
pub(crate) enum Argument {
    Literal(Literal),
    /// `sizes => [100, 50]`.
    Integers(Vec<u32>),
}

/// The table a call to `spec` reads, and the call as SQL would spell it, with
/// the seed used.
pub(crate) fn table(
    spec: &'static TraversalSpec,
    arguments: &[(String, Argument)],
) -> Result<(String, StreamingTable)> {
    let mut sizes: &[u32] = &[];
    let mut values: Vec<(&str, Value)> = Vec::new();
    let mut written = Vec::new();
    for p in spec.params {
        let given = arguments.iter().find(|(n, _)| n == p.name).map(|(_, a)| a);
        let mut value = match (given, p.default) {
            (Some(Argument::Integers(list)), _) => {
                sizes = list;
                written.push(format!("{} => {list:?}", p.name));
                continue;
            }
            (Some(Argument::Literal(l)), _) => check(spec, p, l)?,
            (None, Some(default)) => default,
            (None, None) => return Err(missing_param(spec, p)),
        };
        match (p.name, value) {
            ("seed", Value::Null) => value = Value::UInt(drawn_seed()),
            // The one of `p` and `m` not given.
            (_, Value::Null) => {
                values.push((p.name, value));
                continue;
            }
            _ => {}
        }
        written.push(format!("{} => {}", p.name, sql_value(&value)));
        values.push((p.name, value));
    }
    let values = Values(values);
    let source = Generated {
        name: spec.name,
        model: model(spec, &values, sizes)?,
        seed: values.integer("seed").expect("a seed is drawn"),
    };
    let schema = Arc::clone(source.schema());
    let table = StreamingTable::try_new(schema, vec![Arc::new(source)])?;
    Ok((format!("{}({})", spec.name, written.join(", ")), table))
}

/// A call's checked literal parameters.
struct Values<'a>(Vec<(&'a str, Value)>);

impl Values<'_> {
    fn get(&self, name: &str) -> Value {
        let found = self.0.iter().find(|(n, _)| *n == name);
        found.expect("every parameter has a value").1
    }

    fn integer(&self, name: &str) -> Option<u64> {
        match self.get(name) {
            Value::UInt(u) => Some(u),
            _ => None,
        }
    }

    fn count(&self, name: &str) -> u32 {
        self.integer(name).expect("a count is checked") as u32
    }

    fn number(&self, name: &str) -> Option<f64> {
        match self.get(name) {
            Value::Float(x) => Some(x),
            _ => None,
        }
    }

    fn float(&self, name: &str) -> f64 {
        self.number(name).expect("a number is checked")
    }
}

/// The model a call draws from, its parameters checked against each other.
fn model(spec: &TraversalSpec, values: &Values, sizes: &[u32]) -> Result<EdgeModel> {
    let f = spec.name;
    Ok(match f {
        "erdos_renyi" => {
            let (n, directed) = (
                values.count("n"),
                values.get("directed") == Value::Bool(true),
            );
            match (values.number("p"), values.integer("m")) {
                (Some(p), None) => EdgeModel::ErdosRenyi { n, p, directed },
                (None, Some(m)) => {
                    let most = pairs(n, directed);
                    if m > most {
                        return Err(plan(format!(
                            "{f}(m =>) must be at most {most}, the pairs of {n} nodes; got {m}"
                        )));
                    }
                    EdgeModel::ErdosRenyiEdges { n, m, directed }
                }
                (given, _) => {
                    let what = given.map_or("needs one of", |_| "takes only one of");
                    return Err(plan(format!(
                        "{f}() {what} p, the probability of each edge, and m, the number of \
                         edges: {f}(n => 1000, p => 0.01) or {f}(n => 1000, m => 5000)"
                    )));
                }
            }
        }
        "barabasi_albert" => {
            let (n, m) = (values.count("n"), values.count("m"));
            if m >= n {
                return Err(plan(format!(
                    "{f}(m =>) must be below n, as each new node joins m earlier ones; got m => \
                     {m}, n => {n}"
                )));
            }
            EdgeModel::BarabasiAlbert { n, m }
        }
        "watts_strogatz" => {
            let (n, k, p) = (values.count("n"), values.count("k"), values.float("p"));
            if k > n {
                return Err(plan(format!(
                    "{f}(k =>) must be at most n; got k => {k}, n => {n}"
                )));
            }
            EdgeModel::WattsStrogatz { n, k, p }
        }
        "rmat" => {
            let model = Rmat {
                scale: values.count("scale"),
                a: values.float("a"),
                b: values.float("b"),
                c: values.float("c"),
            };
            let sum = model.a + model.b + model.c;
            // Decimals that add up to 1 may not as binary fractions.
            if sum > 1.0 + 1e-9 {
                return Err(plan(format!(
                    "{f}(): a, b and c are probabilities of one choice, so they add up to at \
                     most 1; got {sum}"
                )));
            }
            EdgeModel::Rmat {
                model,
                edges: u64::from(values.count("edge_factor")) << model.scale,
            }
        }
        "stochastic_block_model" => {
            let nodes: u64 = sizes.iter().map(|&s| u64::from(s)).sum();
            if nodes > u64::from(u32::MAX) {
                return Err(plan(format!(
                    "{f}(sizes =>) must add up to less than 2^32 nodes; got {nodes}"
                )));
            }
            EdgeModel::StochasticBlock {
                sizes: sizes.to_vec(),
                p_in: values.float("p_in"),
                p_out: values.float("p_out"),
            }
        }
        other => unreachable!("no generator {other}"),
    })
}

static SCHEMA: LazyLock<SchemaRef> = LazyLock::new(|| {
    Arc::new(Schema::new(vec![
        Field::new("src", DataType::Int64, false),
        Field::new("dst", DataType::Int64, false),
    ]))
});

/// A generator call's rows.
#[derive(Debug, Clone)]
struct Generated {
    name: &'static str,
    model: EdgeModel,
    seed: u64,
}

/// A generator call being read.
struct Reading {
    call: Generated,
    /// The generated edges, once the first row is asked for, and the memory
    /// held for them.
    edges: Option<(Arc<EdgeBlocks>, MemoryReservation)>,
    context: Arc<TaskContext>,
    next: u64,
}

impl PartitionStream for Generated {
    fn schema(&self) -> &SchemaRef {
        &SCHEMA
    }

    fn execute(&self, context: Arc<TaskContext>) -> SendableRecordBatchStream {
        let batch_size = context.session_config().batch_size();
        let reading = Reading {
            call: self.clone(),
            edges: None,
            context,
            next: 0,
        };
        let rows = futures::stream::try_unfold(reading, |mut reading| async move {
            let batches = reading.read().await?;
            Ok::<_, DataFusionError>(batches.map(|b| (futures::stream::iter(b), reading)))
        })
        .try_flatten()
        .map_ok(move |batch| super::exec::sliced(batch, batch_size))
        .try_flatten();
        Box::pin(RecordBatchStreamAdapter::new(Arc::clone(&SCHEMA), rows))
    }
}

impl Reading {
    /// The batches of the next few blocks; `None` past the last.
    async fn read(&mut self) -> Result<Option<Vec<Result<RecordBatch>>>> {
        let edges = match &self.edges {
            Some((edges, _)) => Arc::clone(edges),
            None => {
                let held = MemoryConsumer::new(self.call.name).register(self.context.memory_pool());
                held.try_grow(usize::try_from(self.call.model.memory()).unwrap_or(usize::MAX))?;
                let Generated { name, model, seed } = self.call.clone();
                let edges = blocking(move || model.generate(seed)).await?;
                let edges = Arc::new(edges.map_err(|OutOfMemory(bytes)| {
                    DataFusionError::ResourcesExhausted(format!(
                        "{name}() needs {bytes} bytes of memory for its edges, which could not \
                         be had"
                    ))
                })?);
                self.edges = Some((Arc::clone(&edges), held));
                edges
            }
        };
        let Blocks { start, end } = edges.next_blocks(self.next);
        if start == end {
            return Ok(None);
        }
        self.next = end;
        let blocks = blocking(move || edges.columns(start..end)).await?;
        let batches = blocks.into_iter().map(|(src, dst)| {
            let (src, dst) = (Int64Array::from(src), Int64Array::from(dst));
            let columns = vec![Arc::new(src) as _, Arc::new(dst) as _];
            Ok(RecordBatch::try_new(Arc::clone(&SCHEMA), columns)?)
        });
        Ok(Some(batches.collect()))
    }
}

async fn blocking<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> Result<R> {
    crate::run_blocking(f)
        .await
        .map_err(|e| DataFusionError::Execution(format!("a graph generator failed: {e}")))
}
