import { test } from 'node:test';
import assert from 'node:assert/strict';
import { outline } from './graph-steps.js';

const isTrigger = (type) => type === 'every' || type === 'when_state';
const graph = (nodes, edges) => ({
  nodes: Object.entries(nodes).map(([id, type]) => ({ id, type })),
  edges: edges.map((e) => {
    const [from, port, to] = e.split(' ');
    return { from, port, to };
  }),
});
const read = (g) => outline(g, isTrigger).map((r) => `${r.n}${r.again ? '*' : ''}${r.loose ? '?' : ''} ${r.node.id} ${r.depth} ${r.port ?? '-'}`);

test('two triggers for the same steps, a guard, parallel steps', () => {
  const g = graph(
    { t1: 'when_state', t2: 'every', c: 'if', a: 'set', b: 'set', w: 'wait' },
    ['t1 out c', 't2 out c', 'c yes a', 'c yes b', 'b out w'],
  );
  assert.deepEqual(read(g), ['1 t1 0 -', '2 t2 0 -', '3 c 0 -', '4 a 0 yes', '5 b 0 -', '6 w 0 -']);
});

test('a fork goes one step in, and a step met twice is only named', () => {
  const g = graph({ t: 'every', c: 'if', y: 'notify', n: 'notify', w: 'wait' }, ['t out c', 'c no n', 'c yes y', 'y out w', 'n out w']);
  assert.deepEqual(read(g), ['1 t 0 -', '2 c 0 -', '3 y 1 yes', '4 w 1 -', '5 n 1 no', '4* w 1 -']);
});

test('a loop, a broken link and a step nothing leads to', () => {
  const g = graph({ t: 'every', a: 'set', b: 'set', lost: 'wait' }, ['t out a', 'a out b', 'b out a', 'b out gone']);
  assert.deepEqual(read(g), ['1 t 0 -', '2 a 0 -', '3 b 0 -', '2* a 0 -', '4? lost 0 -']);
});
