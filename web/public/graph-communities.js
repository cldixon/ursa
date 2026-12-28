// The colours of a drawing that has none of its own: the communities its
// graph falls into, which the layout worker finds (Louvain's, over the edges
// drawn). Each is named by its largest node, "Denver (DEN)", as a number
// would say nothing; its tooltip says it. The legend does not: nobody asked for
// these, and a drawing with COLOR BY, or groups, keeps its own.
//
// No DOM and no wasm in it: tests/graph-communities.test.ts runs it on the
// server.

/** A drawing of fewer nodes has no communities coloured: it is read node by node. */
export const LEAST_NODES = 200;
/** What a node's tooltip calls them. */
export const COMMUNITY = "community";
/** A node of no community told apart. */
const OTHER = 8;

/** Whether a drawing is to be coloured by its communities, if it has any. */
export function worthColouring(graph) {
  return !graph.color && !graph.grouped && !graph.layout && graph.n >= LEAST_NODES;
}

/**
 * The communities of all `graph.n` nodes, of which `of` has the first: a node
 * added since takes the community of a neighbour that has one.
 */
export function communityOf(graph, of) {
  const color = new Uint32Array(graph.n).fill(OTHER);
  color.set(of.length > graph.n ? of.subarray(0, graph.n) : of);
  if (graph.n <= of.length) return color;
  for (let e = 0; e < graph.src.length; e++) {
    const [a, b] = [graph.src[e], graph.dst[e]];
    if (a >= of.length && color[a] === OTHER) color[a] = color[b];
    else if (b >= of.length && color[b] === OTHER) color[b] = color[a];
  }
  return color;
}

/** `graph` (graph-data.js's drawing) coloured by the communities `of`, names and all, unless it has colours already. */
export function coloursOf(graph, of, degree) {
  if (graph.color || graph.grouped) return graph;
  const color = communityOf(graph, of);
  const counts = new Array(OTHER + 1).fill(0);
  const largest = new Array(OTHER).fill(-1);
  for (let i = 0; i < graph.n; i++) {
    if (graph.removed[i] & 1) continue;
    const c = color[i];
    counts[c]++;
    if (c < OTHER && (largest[c] < 0 || degree[i] > degree[largest[c]])) largest[c] = i;
  }
  const shown = largest.filter((i) => i >= 0).length;
  if (!shown) return graph;
  // The numbers are by size already, so none is skipped but by what is hidden.
  const last = largest.findLastIndex((i) => i >= 0) + 1;
  graph.colorBy = COMMUNITY;
  graph.colorFound = true;
  graph.color = color;
  graph.colorLabels = largest.slice(0, last).map((i) => (i < 0 ? "none shown" : (graph.nameOf(i) ?? String(graph.ids.get(i)))));
  graph.colorCounts = counts.slice(0, last);
  graph.colorOther = counts[OTHER];
  graph.colorMissing = 0;
  return graph;
}
