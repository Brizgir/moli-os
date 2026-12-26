import { test } from 'node:test';
import assert from 'node:assert/strict';
import { alone, byRoom, everyone, takes, tally } from './covers.js';

const cover = (id, room, { semantic = 'other', values = ['open', 'stop', 'close', 'my'] } = {}) => ({
  id,
  room,
  points: [{ key: 'control', kind: { type: 'enum', values }, access: { read: false, write: true }, semantic }],
});
const ids = (list) => list.map((d) => d.id);
const names = { roomOf: (d) => d.room, nameOf: (id) => id };

const bedroom = cover('a', 'Chambre');
const sofa = cover('z', 'Salon');
const balcony = cover('b', 'Salon');
const garage = cover('g', 'Garage', { semantic: 'control' });
const lost = cover('l', null);
const house = [bedroom, sofa, balcony, garage, lost];

test('room by room, in the house’s order, no room last', () => {
  const rooms = byRoom(house, { order: ['Salon', 'Chambre'], ...names });
  assert.deepEqual(
    rooms.map((r) => [r.room, ids(r.list)]),
    [
      ['Salon', ['b', 'z']],
      ['Chambre', ['a']],
      ['Garage', ['g']],
      [null, ['l']],
    ],
  );
});

test('the whole house: none that goes alone, no silent one, the protected room last', () => {
  assert.equal(alone(garage), true);
  assert.equal(alone({ ...cover('s', 'Terrasse'), model: 'PositionableHorizontalAwning' }), true);
  assert.equal(alone(sofa), false);
  const to = (word, dead = []) => ids(everyone(house, word, { reachable: (id) => !dead.includes(id), isProtected: (d) => d.room === 'Chambre' }));
  assert.deepEqual(to('close'), ['z', 'b', 'l', 'a']);
  assert.deepEqual(to('close', ['z']), ['b', 'l', 'a']);
  const plain = cover('p', 'Salon', { values: ['open', 'close'] });
  assert.equal(takes(plain, 'stop'), false);
  assert.deepEqual(ids(everyone([plain], 'stop', { reachable: () => true, isProtected: () => false })), []);
});

test('half way is open, and a silent motor is unknown', () => {
  const state = { a: { percent_control: 0 }, z: { percent_control: 30 }, b: { open: false }, g: { open: true } };
  assert.deepEqual(
    tally(house, (id, key) => state[id]?.[key]),
    { open: 2, closed: 2, unknown: 1 },
  );
});
