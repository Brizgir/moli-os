import { test } from 'node:test';
import assert from 'node:assert/strict';
import { TRAVEL, heading, lightOf, over, position, shortName, stuck, viewOf } from './shutter-motion.js';

const T = 1_000_000;
const half = T + TRAVEL / 2;

test('at rest: what the motor said', () => {
  assert.equal(position({ pos: 40, moving: false, now: T }), 40);
  assert.equal(position({ pos: null, moving: true, now: T }), null);
});

test('it goes down at the motor’s pace, and waits for its word at the end', () => {
  const s = { pos: 100, posAt: T - 9e5, moving: true, movingAt: T };
  assert.equal(position({ ...s, now: T }), 100);
  assert.equal(position({ ...s, now: half }), 50);
  assert.equal(position({ ...s, now: T + 60_000 }), 3);
  // A phone whose clock is late.
  assert.equal(position({ ...s, now: T - 5000 }), 100);
});

test('a report on the way takes over, towards the nearest end', () => {
  const s = { pos: 9, posAt: T + 15_300, moving: true, movingAt: T };
  assert.equal(heading(s), 0);
  assert.equal(position({ ...s, now: T + 15_300 }), 9);
  assert.equal(position({ ...s, now: T + 30_000 }), 3);
  assert.equal(heading({ ...s, pos: 95 }), 100);
});

test('half way with no order from here: nobody knows, it stays', () => {
  assert.equal(position({ pos: 40, posAt: T - 9e5, moving: true, movingAt: T, now: half }), 40);
});

test('an order from here says where, even turned back on the way', () => {
  const s = { pos: 100, posAt: T - 9e5, moving: true, movingAt: T };
  assert.equal(position({ ...s, order: { to: 60, from: 100, at: T - 500 }, now: T + 60_000 }), 60);
  const back = { to: 100, from: 50, at: half };
  assert.equal(position({ ...s, order: back, now: half }), 50);
  assert.equal(position({ ...s, order: back, now: half + TRAVEL / 4 }), 75);
  // « Stop »: where it was.
  assert.equal(position({ ...s, order: { to: 50, from: 50, at: half, hold: true }, now: T + 60_000 }), 50);
});

test('stuck: stopped before the end, or never left', () => {
  const order = { to: 0, from: 100, at: T };
  const s = { pos: 40, moving: false, movingAt: T + 9000, order };
  assert.equal(stuck({ ...s, now: T + 10_000 }), false);
  assert.equal(stuck({ ...s, now: T + 13_000 }), true);
  assert.equal(stuck({ ...s, pos: 2, now: T + 13_000 }), false);
  assert.equal(stuck({ ...s, moving: true, now: T + 13_000 }), false);
  assert.equal(stuck({ ...s, order: null, now: T + 13_000 }), false);
  assert.equal(stuck({ ...s, order: { ...order, hold: true }, now: T + 13_000 }), false);
  // Carried out, or taken to the other end by the wall switch: forgotten.
  assert.equal(over({ ...s, pos: 0, now: T + 13_000 }), true);
  assert.equal(over({ ...s, pos: 0, now: T + 10_000 }), false);
  assert.equal(over({ ...s, now: T + 13_000 }), false);
  assert.equal(over({ ...s, pos: 100, now: T + 13_000 }), true);
  const still = { pos: 100, moving: false, movingAt: T - 9e5, order };
  assert.equal(stuck({ ...still, now: T + 13_000 }), false);
  assert.equal(stuck({ ...still, now: T + 31_000 }), true);
});

test('day, dusk and night', () => {
  assert.deepEqual(lightOf(30), { night: 0, dusk: 0 });
  assert.deepEqual(lightOf(-33), { night: 1, dusk: 0 });
  assert.equal(lightOf(0).dusk, 1);
  assert.deepEqual(lightOf(null, false), { night: 1, dusk: 0 });
  assert.deepEqual(lightOf(null), { night: 0, dusk: 0 });
});

test('a view and a short name for each', () => {
  assert.equal(viewOf('Volet balcon', 'Salon'), 'balcon');
  assert.equal(viewOf('Volet escalier', 'Cuisine'), 'rue');
  assert.equal(viewOf('Volet 1', 'Salon'), 'jardin');
  assert.equal(viewOf('Volet chambre', null), 'campagne');
  assert.equal(shortName('Volet canapé'), 'Canapé');
  assert.equal(shortName('Volet'), 'Volet');
});
