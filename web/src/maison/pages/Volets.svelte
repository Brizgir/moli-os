<script>
  import { hub, home, value, note, nameOf, roomOf, roomNamed, hidden, reachable, deviceKind, protectedRoom } from '../lib/home.svelte.js';
  import { alone, byRoom, everyone, tally } from '../lib/covers.js';
  import { lightNow, motionOf, send, watchShutters } from '../lib/shutters.svelte.js';
  import { shortName, viewOf } from '../lib/shutter-motion.js';
  import { t } from '../../lib/i18n.svelte.js';
  import Icon from '../ui/Icon.svelte';
  import ShutterCard from '../ui/ShutterCard.svelte';
  import ShutterWindow from '../ui/ShutterWindow.svelte';

  /** The house's front with every shutter as it is, one order for all of
   *  them (never a gate, a garage door or an awning), then each one, room by
   *  room. */
  const covers = $derived(Object.values(hub.devices ?? {}).filter((d) => !hidden(d.id) && deviceKind(d) === 'cover'));
  const shutters = $derived(covers.filter((d) => !alone(d)));
  const rooms = $derived(byRoom(covers, { order: (home.config?.rooms ?? []).map((r) => roomNamed(r.name)), roomOf, nameOf }));
  const count = $derived(tally(shutters, value));
  const light = $derived(lightNow());
  // The front, in the order of the cards below.
  const front = $derived(rooms.flatMap((r) => r.list).filter((d) => !alone(d)));
  $effect(() => watchShutters(covers.map((d) => d.id)));

  /** Where a shutter of the front is, as its card shows it. */
  function placed(id) {
    const motion = motionOf(id);
    const open = value(id, 'open');
    return { ...motion, at: motion.at ?? (open == null ? null : open ? 100 : 0) };
  }

  const show = (id) => document.getElementById(`volet-${id}`)?.scrollIntoView({ block: 'center' });

  const guarded = (d) => protectedRoom(roomOf(d));

  const summary = $derived(
    [
      count.open ? t('maison.volets.ouverts', { count: count.open }) : '',
      count.closed ? t('maison.volets.fermes', { count: count.closed }) : '',
      count.unknown ? t('maison.volets.inconnus', { count: count.unknown }) : '',
    ]
      .filter(Boolean)
      .join(' · '),
  );

  /** The order for the whole house going out: the last one asked. */
  let turn = 0;
  // [order, catalogue key of its button, icon, key for one shutter]
  const ALL = [
    ['open', 'maison.volets.tout_ouvrir', 'arrow-up', 'commun.volet.ouvrir'],
    ['stop', 'maison.volets.tout_arreter', 'stop', 'commun.volet.stop'],
    ['close', 'maison.volets.tout_fermer', 'arrow-down', 'commun.volet.fermer'],
  ];

  /** One after the other: the box takes them in a row. A new order (stop!)
   *  takes the place of the one still going out. */
  async function all(word, key) {
    const mine = ++turn;
    const list = everyone(shutters, word, { reachable, isProtected: guarded });
    for (const [i, d] of list.entries()) {
      if (turn !== mine) return;
      const done = await send(d.id, 'control', word, t('commun.action', { label: nameOf(d.id), action: t(key).toLowerCase() }));
      if (done === 'held') {
        // The code is asked for this one: the others wait for it too.
        const left = list.length - i - 1;
        if (left) note(t('maison.volets.reste', { count: left }));
        break;
      }
    }
  }
</script>

<div class="volets">
  <header>
    <h1 class="page-title">{t('maison.volets.titre')}</h1>
    <p class="page-sub">{summary || t('maison.volets.sous_titre')}</p>
  </header>

  {#if !covers.length}
    <p class="card muted">{t('maison.volets.aucun')} <a href="#/systeme">{t('commun.nav.systeme')}</a></p>
  {:else}
    {#if shutters.length > 1}
      <section class="card everyone">
        <h2>{t('maison.volets.toute_la_maison')}</h2>
        <div class="orders" role="group" aria-label={t('maison.volets.toute_la_maison')}>
          {#each ALL as [word, key, icon, one] (word)}
            <button onclick={() => all(word, one)}><Icon name={icon} size={20} />{t(key)}</button>
          {/each}
        </div>
        <ul class="front">
          {#each front as d (d.id)}
            {@const at = placed(d.id)}
            <li>
              <button onclick={() => show(d.id)} class:dim={!reachable(d.id)}>
                <span class="pane"><ShutterWindow at={at.at} view={viewOf(nameOf(d.id), roomOf(d))} {light} moving={at.moving} stuck={at.stuck} /></span>
                {shortName(nameOf(d.id))}
              </button>
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    <div class="rooms">
      {#each rooms as r (r.room ?? '')}
        <section class="card">
          <h2>
            {r.room ?? t('maison.volets.sans_piece')}
            {#if r.room && protectedRoom(r.room)}<span class="lock" title={t('maison.volets.protegee')}><Icon name="lock" size={16} /><span class="sr">{t('maison.volets.protegee')}</span></span>{/if}
          </h2>
          <div class="list">
            {#each r.list as d (d.id)}<ShutterCard id={d.id} {light} />{/each}
          </div>
        </section>
      {/each}
    </div>
  {/if}
</div>

<style>
  .volets {
    display: grid;
    gap: var(--sp-5);
  }

  h2 {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    margin: 0;
    font-size: var(--fs-lg);
  }

  .lock {
    display: inline-flex;
    color: var(--ink-3);
  }

  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
  }

  .everyone {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-3) var(--sp-5);
  }

  .orders {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .orders button {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: var(--sp-2);
    min-height: 48px;
    padding: 0 var(--sp-5);
    border: 0;
    border-radius: 999px;
    background: var(--surface-3);
    color: var(--ink);
    font: inherit;
    font-weight: 650;
    cursor: pointer;
  }

  /* The front of the house: each window takes you to its card. */
  .front {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(60px, 1fr));
    gap: var(--sp-3);
    width: 100%;
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .front button {
    display: grid;
    gap: var(--sp-1);
    justify-items: center;
    align-content: start;
    width: 100%;
    padding: 0;
    border: 0;
    border-radius: 10px;
    background: none;
    color: var(--ink-2);
    font: inherit;
    font-size: var(--fs-xs);
    text-align: center;
    overflow-wrap: anywhere;
    cursor: pointer;
  }

  .front .dim {
    opacity: 0.55;
  }

  .pane {
    --frame: 3px;
    --bar: 4px;
    --slat: 5px;
    display: block;
    width: 100%;
    max-width: 120px;
    aspect-ratio: 4 / 5;
    border-radius: 10px;
  }

  .rooms {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 340px), 1fr));
    align-items: start;
    gap: var(--sp-5);
  }

  .rooms section {
    display: grid;
    gap: var(--sp-3);
  }

  .list {
    display: grid;
    gap: var(--sp-3);
  }

  @media (max-width: 767.98px) {
    .orders {
      display: grid;
      grid-template-columns: repeat(3, minmax(0, 1fr));
      width: 100%;
    }

    .orders button {
      flex-direction: column;
      gap: 2px;
      min-height: 64px;
      padding: var(--sp-2);
      border-radius: var(--r-sm);
      font-size: var(--fs-sm);
    }
  }
</style>
