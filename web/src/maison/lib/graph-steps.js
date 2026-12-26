// An automation's graph as a list of steps, top to bottom in the order the
// engine takes them: what a phone shows instead of the wide drawing. Pure:
// tested by `graph-steps.test.js`.

const PORT_ORDER = ['out', 'yes', 'ok', 'no', 'timeout'];

/** `[{ node, n, depth, port, again }]`: `n` its number; `depth` how many
 *  forks it is under; `port` the answer that leads to it, on the first step
 *  of that answer; `again` a step already listed (`n` says which). Steps
 *  nothing leads to come last (`loose`). */
export function outline(graph, isTrigger) {
  const byId = new Map(graph.nodes.map((n) => [n.id, n]));
  const numbers = new Map();
  const rows = [];

  function add(node, depth, port, more = {}) {
    numbers.set(node.id, numbers.size + 1);
    rows.push({ node, n: numbers.get(node.id), depth, port, again: false, ...more });
  }

  function follow(node, depth) {
    const links = graph.edges.filter((e) => e.from === node.id && byId.has(e.to));
    const used = PORT_ORDER.filter((p) => links.some((e) => e.port === p));
    const under = depth + (used.length > 1 ? 1 : 0);
    for (const port of used) {
      links.filter((e) => e.port === port).forEach((e, i) => visit(byId.get(e.to), under, i || port === 'out' ? null : port));
    }
  }

  function visit(node, depth, port) {
    const n = numbers.get(node.id);
    if (n) {
      rows.push({ node, n, depth, port, again: true });
      return;
    }
    add(node, depth, port);
    follow(node, depth);
  }

  const triggers = graph.nodes.filter((n) => isTrigger(n.type));
  for (const node of triggers) add(node, 0, null);
  for (const node of triggers) {
    // Two triggers leading to the same steps: listed once.
    const links = graph.edges.filter((e) => e.from === node.id && byId.has(e.to) && !numbers.has(e.to));
    for (const e of links) visit(byId.get(e.to), 0, null);
  }
  for (const node of graph.nodes) if (!numbers.has(node.id)) add(node, 0, null, { loose: true });
  return rows;
}
