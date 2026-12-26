<script>
  import { hub, home, value, act, note, nameOf, roomOf, roomNamed, hidden, reachable, deviceKind, protectedRoom } from '../lib/home.svelte.js';
  import { alone, byRoom, everyone, tally } from '../lib/covers.js';
  import { t } from '../../lib/i18n.svelte.js';
  import Icon from '../ui/Icon.svelte';
  import ShutterCard from '../ui/ShutterCard.svelte';

  /** Every shutter of the house, room by room, and one order for all of
   *  them (never a gate, a garage door or an awning). */
  const covers = $derived(Object.values(hub.devices ?? {}).filter((d) => !hidden(d.id) && deviceKind(d) === 'cover'));
  const shutters = $derived(covers.filter((d) => !alone(d)));
  const rooms = $derived(byRoom(covers, { order: (home.config?.rooms ?? []).map((r) => roomNamed(r.name)), roomOf, nameOf }));
  const count = $derived(tally(shutters, value));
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
      const done = await act(`${d.id}/control`, word, t('commun.action', { label: nameOf(d.id), action: t(key).toLowerCase() }));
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
            {#each r.list as d (d.id)}<ShutterCard id={d.id} />{/each}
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
