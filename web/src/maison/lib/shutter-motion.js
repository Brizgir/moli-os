// Where a shutter is while it moves, what is behind its window, and how
// much of the night there is. Pure: tested by `shutter-motion.test.js`,
// fed by `lib/shutters.svelte.js`. Positions: 100 is open, 0 closed.

/** A whole travel, in ms: measured on Somfy motors (17 s; the box says
 *  where they are only near the end). */
export const TRAVEL = 17_000;
/** The estimate stops short of an end: only the motor says it is there. */
const SHORT = 3;
/** An order the motor has not followed at all by then, it never took. */
const NEVER_LEFT = 30_000;
/** The last report comes a little after the motor has stopped. */
const SETTLED = 3000;

const near = (a, b) => Math.abs(a - b) <= SHORT;

/** Where it is going (0–100), null when nobody can tell: the order given
 *  here, else the end it left or the one it is about to reach.
 *  `order`: `{ to, from, at }`. */
export function heading({ pos, posAt, movingAt, order }) {
  if (order) return order.to;
  if (posAt > movingAt) return pos < 50 ? 0 : 100;
  if (near(pos, 0)) return 100;
  if (near(pos, 100)) return 0;
  return null;
}

/** Where a shutter is now: its last report, carried on at the motor's pace
 *  while it moves. */
export function position({ pos, posAt = 0, moving, movingAt = 0, order = null, now }) {
  if (pos == null || !moving) return pos ?? null;
  const to = heading({ pos, posAt, movingAt, order });
  if (to == null) return order?.from ?? pos;
  const said = Math.max(posAt, movingAt);
  const own = order && order.at > said;
  const from = own ? order.from : pos;
  const gone = (Math.max(0, now - (own ? order.at : said)) / TRAVEL) * 100;
  const stop = to === 0 ? Math.min(from, SHORT) : to === 100 ? Math.max(from, 100 - SHORT) : to;
  return to < from ? Math.max(stop, from - gone) : Math.min(stop, from + gone);
}

/** Whether the motor is done with an order: it has moved and stopped, or it
 *  never left. */
const done = ({ moving, movingAt = 0, order, now }) =>
  !moving && (movingAt > order.at ? now - movingAt > SETTLED : now - order.at > NEVER_LEFT);

/** Whether a shutter stopped short of where it was sent. At the other end
 *  after a move, someone took it there: nothing is wrong. */
export function stuck(s) {
  const { pos, movingAt = 0, order } = s;
  if (!order || order.to == null || order.hold || pos == null || near(pos, order.to) || !done(s)) return false;
  return !(movingAt > order.at && (near(pos, 0) || near(pos, 100)));
}

/** Whether an order has nothing left to tell: carried out, or overtaken. */
export const over = (s) => done(s) && !stuck(s);

/** The light outside from the sun's height (degrees), or from day/night
 *  alone: `night` and `dusk`, 0 to 1. */
export function lightOf(elevation, daylight = null) {
  if (elevation == null) return { night: daylight === false ? 1 : 0, dusk: 0 };
  const night = Math.min(1, Math.max(0, (2 - elevation) / 10));
  const dusk = Math.max(0, 1 - Math.abs(elevation) / 7);
  return { night, dusk };
}

/** The view behind a window (`balcon`, `jardin`, `rue`, `campagne`), from
 *  the shutter's name and its room's: its name first. */
export function viewOf(name = '', room = '') {
  for (const words of [name, room ?? '']) {
    if (/balcon|terras|v[ée]randa/i.test(words)) return 'balcon';
    if (/rue|street|bureau|office|escalier|stair|entr[ée]e|hall/i.test(words)) return 'rue';
    if (/jardin|garden|salon|living|s[ée]jour|canap|sofa|cuisine|kitchen|manger|dining/i.test(words)) return 'jardin';
  }
  return 'campagne';
}

/** « Volet canapé » under the title « Volets »: « Canapé ». */
export function shortName(name) {
  const rest = name.replace(/^(volets?|stores?|shutters?|blinds?)\s+(?=\S)/i, '');
  return rest.charAt(0).toUpperCase() + rest.slice(1);
}
