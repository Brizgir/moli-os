// The shutters as they move: the orders given from this screen, and a clock
// that ticks only while one is on its way. The arithmetic is in
// `shutter-motion.js`.

import { hub, act, value, since } from './home.svelte.js';
import { heading, lightOf, over, position, stuck } from './shutter-motion.js';

/** The last order given here to each shutter: `{ to, from, at, hold }`. */
const orders = $state({});
const clock = $state({ now: Date.now() });

const STEP = 200;
const calm = () => window.matchMedia('(prefers-reduced-motion: reduce)').matches;

const facts = (id) => ({
  pos: value(id, 'percent_control'),
  posAt: since(id, 'percent_control') ?? 0,
  moving: value(id, 'moving') === true,
  movingAt: since(id, 'moving') ?? 0,
  order: orders[id] ?? null,
  now: clock.now,
});

/** A shutter on screen: `at` (0–100, null: unknown), `moving`, `to` (where
 *  it goes, null: unknown), `stuck` (it stopped short of its order). */
export function motionOf(id) {
  const f = facts(id);
  return {
    at: f.moving && calm() ? f.pos : position(f),
    moving: f.moving,
    to: f.moving && f.pos != null ? heading(f) : null,
    stuck: stuck(f),
  };
}

/** Keeps the clock going while a shutter moves or an order may still fail,
 *  and forgets the orders carried out; for an `$effect` of the page. */
export function watchShutters(ids) {
  const busy = ids.some((id) => value(id, 'moving') === true);
  if (!busy && !ids.some((id) => orders[id])) return;
  const tick = () => {
    clock.now = Date.now();
    for (const id of ids) if (orders[id] && over(facts(id))) delete orders[id];
  };
  const timer = setInterval(tick, busy ? STEP : 1000);
  return () => clearInterval(timer);
}

/** Sends an order (`key` `control` or `percent_control`) and keeps where it
 *  leads; the answer is `act`'s. */
export async function send(id, key, word, label) {
  clock.now = Date.now();
  const from = position(facts(id)) ?? null;
  const done = await act(`${id}/${key}`, word, label);
  if (done !== 'ok') return done;
  const to = key === 'percent_control' ? word : { open: 100, close: 0, stop: from }[word];
  // The favourite position is the motor's own: nobody here knows it.
  if (from == null || to == null) orders[id] = { to: null, from, at: Date.now() };
  else orders[id] = { to, from, at: Date.now(), hold: word === 'stop' };
  return done;
}

/** The light outside now: the sun's height, else the weather's day or night. */
export function lightNow() {
  const devices = Object.values(hub.devices ?? {});
  const sun = devices.find((d) => d.state?.elevation && d.state?.azimuth);
  const weather = devices.find((d) => d.state?.daylight);
  return lightOf(sun?.state.elevation.value ?? null, weather?.state.daylight.value ?? null);
}
