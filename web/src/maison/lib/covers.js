// The shutters' page, room by room, and which ones « Tout fermer » takes.
// Pure: tested by `covers.test.js`, fed by `pages/Volets.svelte`.

const control = (d) => (d.points ?? []).find((p) => p.key === 'control' && p.access?.write);

/** A gate or a garage door (its order has the `control` semantic), an
 *  awning (the wind…): a person orders it on its own, never with the rest
 *  of the house. */
export const alone = (d) => control(d)?.semantic === 'control' || /awning|pergola/i.test(d.model ?? '');

/** Whether the device takes this word (`open`, `stop`, `close`, `my`). */
export const takes = (d, word) => !!control(d)?.kind?.values?.includes(word);

/** `[{ room, list }]`: the rooms in the house's order, then the unknown
 *  ones by name, the devices without a room (`room: null`) last. */
export function byRoom(covers, { order = [], roomOf, nameOf }) {
  const map = new Map();
  for (const d of covers) {
    const room = roomOf(d) ?? null;
    if (!map.has(room)) map.set(room, []);
    map.get(room).push(d);
  }
  const at = (room) => (room == null ? Infinity : order.includes(room) ? order.indexOf(room) : order.length);
  return [...map.entries()]
    .map(([room, list]) => ({ room, list: list.sort((a, b) => nameOf(a.id).localeCompare(nameOf(b.id))) }))
    .sort((a, b) => (at(a.room) === at(b.room) ? String(a.room).localeCompare(String(b.room)) : at(a.room) - at(b.room)));
}

/** The shutters an order for the whole house goes to: those that answer and
 *  take the word, none that goes alone; a protected room's last (its order may wait
 *  for the code, the others must not wait with it). */
export function everyone(covers, word, { reachable, isProtected }) {
  const list = covers.filter((d) => !alone(d) && takes(d, word) && reachable(d.id));
  return [...list.filter((d) => !isProtected(d)), ...list.filter(isProtected)];
}

/** `{ open, closed, unknown }`: a shutter half way counts as open; one that
 *  never says where it is (Somfy RTS), as unknown. */
export function tally(covers, value) {
  const count = { open: 0, closed: 0, unknown: 0 };
  for (const d of covers) {
    const pos = value(d.id, 'percent_control');
    const open = pos != null ? pos > 0 : value(d.id, 'open');
    count[open == null ? 'unknown' : open ? 'open' : 'closed'] += 1;
  }
  return count;
}
