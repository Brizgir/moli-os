<script>
  import { home, device, value, act, note, roomList, lampsOf, protectedRoom, shownOn } from '../lib/home.svelte.js';
  import { t } from '../../lib/i18n.svelte.js';
  import Icon from './Icon.svelte';

  /** The house's scenes (device `scenes:maison`): one tap, the lights of
   *  several rooms take the look a person saved; the one in place is marked.
   *  « Gérer » saves the lights as they are now, changes or removes a scene,
   *  and says which rooms follow the rhythm of the day. */
  const ID = 'scenes:maison';
  const ICONS = ['palette', 'sofa', 'movie', 'moon', 'sunset', 'sun', 'party', 'candle', 'fire', 'book', 'heart', 'stars'];
  const point = (key) => device(ID)?.points.find((p) => p.key === key && p.access?.write);

  let data = $state(null);
  let managing = $state(false);
  let creating = $state(false);
  let busy = $state(false);
  let sure = $state(null);
  let name = $state('');
  let icon = $state(ICONS[0]);
  let picked = $state([]);

  async function load() {
    try {
      const res = await fetch('/api/scenes');
      if (res.ok) data = await res.json();
    } catch {
      /* the card stays as it was */
    }
  }
  // The device lists the scenes: another screen's change shows here too.
  const known = $derived((point('scene')?.kind?.values ?? []).join());
  $effect(() => {
    void known;
    load();
  });

  const list = $derived(data?.scenes ?? []);
  const now = $derived(value(ID, 'scene'));
  const hasRhythm = $derived(!!point('rhythm'));
  const rhythm = $derived(value(ID, 'rhythm') === true);
  // A protected room is never part of a scene: anyone may ask for one.
  const rooms = $derived(
    roomList()
      .filter((r) => !protectedRoom(r.name))
      .map((r) => ({ name: r.name, lamps: lampsOf(r) }))
      .filter((r) => r.lamps.length),
  );
  const lampsIn = (names) => [...new Set(rooms.filter((r) => names.includes(r.name)).flatMap((r) => r.lamps))];
  const following = $derived(rooms.filter((r) => r.lamps.some((id) => data?.rhythm?.lights.includes(id))).map((r) => r.name));

  // The scene's own colours on its button.
  function swatch(s) {
    const tints = s.lights.filter((l) => !l.off).map((l) => l.color ?? ((l.white ?? 2700) >= 4000 ? '#eef3ff' : '#ffd9a8'));
    const all = [...new Set(tints)].slice(0, 5);
    return all.length > 1 ? `conic-gradient(${[...all, all[0]].join(', ')})` : (all[0] ?? 'var(--surface-3)');
  }
  const pale = (s) => !s.lights.some((l) => l.color);

  async function send(method, path, body, after) {
    busy = true;
    try {
      const res = await fetch(path, {
        method,
        headers: { 'content-type': 'application/json', 'x-moli-origin': 'ui' },
        body: body && JSON.stringify(body),
      });
      if (res.status === 403) {
        // A person's gesture: the code first, then the same request again.
        home.held = { label: t('maison.accueil.scenes'), reason: 'ton code', custom: () => send(method, path, body, after) };
        return;
      }
      const answer = await res.json().catch(() => null);
      if (!res.ok) throw new Error(answer?.error ?? res.statusText);
      data = answer;
      after?.();
    } catch (e) {
      note(t('maison.accueil.scene_erreur', { message: e.message }), 'error');
    } finally {
      busy = false;
    }
  }

  function start() {
    name = '';
    icon = ICONS[0];
    picked = rooms.filter((r) => r.lamps.some((id) => shownOn(id))).map((r) => r.name);
    creating = true;
  }
  const pick = (room) => (picked = picked.includes(room) ? picked.filter((r) => r !== room) : [...picked, room]);
  const saved = (nom) => note(t('maison.accueil.scene_enregistree', { nom }), 'info');

  function create(e) {
    e.preventDefault();
    const nom = name.trim();
    send('POST', '/api/scenes', { name: nom, icon, lights: lampsIn(picked) }, () => {
      creating = false;
      saved(nom);
    });
  }
  const again = (s) => send('PUT', `/api/scenes/${s.id}`, { lights: s.lights.map((l) => l.id) }, () => saved(s.name));
  function remove(s) {
    if (sure !== s.id) {
      sure = s.id;
      return;
    }
    sure = null;
    send('DELETE', `/api/scenes/${s.id}`, undefined, () => note(t('maison.accueil.scene_supprimee', { nom: s.name }), 'info'));
  }
  const follow = (room) => {
    const names = following.includes(room) ? following.filter((r) => r !== room) : [...following, room];
    send('PUT', '/api/rhythm', { lights: lampsIn(names) });
  };
</script>

{#if data && rooms.length}
  <div class="scenes">
    <div class="head">
      <span class="title"><Icon name="movie" size={16} />{t('maison.accueil.scenes')}</span>
      <div class="tools">
        {#if hasRhythm}
          <button class="pill" class:on={rhythm} onclick={() => act(`${ID}/rhythm`, !rhythm, t('maison.accueil.rythme'))} aria-pressed={rhythm}>
            <Icon name="sunset" size={16} />{t('maison.accueil.rythme')}
          </button>
        {/if}
        <button class="pill" aria-expanded={managing} onclick={() => ((managing = !managing), (creating = false), (sure = null))}>
          {managing ? t('maison.accueil.scene_fini') : t('maison.accueil.scene_gerer')}
        </button>
      </div>
    </div>

    {#if list.length}
      <div class="strip" role="group" aria-label={t('maison.accueil.scenes')}>
        {#each list as s (s.id)}
          <button class="look" class:on={now === s.id} onclick={() => act(`${ID}/scene`, s.id, s.name)} aria-pressed={now === s.id}>
            <span class="swatch" class:pale={pale(s)} style:background={swatch(s)}><Icon name={s.icon ?? 'palette'} size={16} /></span>
            <span class="name">{s.name}</span>
          </button>
        {/each}
      </div>
    {:else if !managing}
      <p class="muted">{t('maison.accueil.scene_aucune')}</p>
    {/if}

    {#if managing}
      {#each list as s (s.id)}
        <div class="line">
          <b>{s.name}</b>
          <button class="btn" disabled={busy} onclick={() => again(s)}>{t('maison.accueil.scene_reprendre')}</button>
          <button class="btn" class:danger={sure === s.id} disabled={busy} onclick={() => remove(s)}>
            {sure === s.id ? t('maison.accueil.scene_confirmer') : t('maison.accueil.scene_supprimer')}
          </button>
        </div>
      {/each}

      {#if creating}
        <form class="form" onsubmit={create}>
          <p class="muted">{t('maison.accueil.scene_aide')}</p>
          <label>
            <span>{t('maison.accueil.scene_nom')}</span>
            <input bind:value={name} maxlength="40" required placeholder={t('maison.accueil.scene_nom_exemple')} />
          </label>
          <div class="chips" role="group" aria-label={t('maison.accueil.scene_icone')}>
            {#each ICONS as i (i)}
              <button type="button" class="icon" class:on={icon === i} aria-pressed={icon === i} aria-label={i} onclick={() => (icon = i)}><Icon name={i} size={18} /></button>
            {/each}
          </div>
          <span class="sub">{t('maison.accueil.scene_pieces')}</span>
          <div class="chips">
            {#each rooms as r (r.name)}
              <button type="button" class="pill" class:on={picked.includes(r.name)} aria-pressed={picked.includes(r.name)} onclick={() => pick(r.name)}>{r.name}</button>
            {/each}
          </div>
          <div class="line">
            <button class="btn primary" disabled={busy || !name.trim() || !picked.length}>{t('maison.accueil.scene_enregistrer')}</button>
            <button type="button" class="btn" onclick={() => (creating = false)}>{t('maison.accueil.scene_annuler')}</button>
          </div>
        </form>
      {:else}
        <div><button class="btn primary" onclick={start}><Icon name="plus" size={16} />{t('maison.accueil.scene_nouvelle')}</button></div>
      {/if}

      <div class="form">
        <span class="sub">{t('maison.accueil.rythme_pieces')}</span>
        <p class="muted">{t('maison.accueil.rythme_aide')}</p>
        <div class="chips">
          {#each rooms as r (r.name)}
            <button class="pill" class:on={following.includes(r.name)} aria-pressed={following.includes(r.name)} disabled={busy} onclick={() => follow(r.name)}>{r.name}</button>
          {/each}
        </div>
      </div>
    {/if}
  </div>
{/if}

<style>
  .scenes {
    grid-template-columns: minmax(0, 1fr);
    margin-top: 18px;
    padding-top: 16px;
    border-top: 1px solid var(--line);
    display: grid;
    gap: var(--sp-3);
  }

  .head,
  .tools,
  .line,
  .chips {
    min-width: 0;
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    flex-wrap: wrap;
  }

  .head {
    justify-content: space-between;
  }

  .line b {
    flex: 1 1 120px;
  }

  .title {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-weight: 700;
    font-size: var(--fs-md);
  }

  .sub {
    font-weight: 650;
    font-size: var(--fs-sm);
  }

  .muted {
    margin: 0;
    color: var(--ink-3);
    font-size: var(--fs-sm);
  }

  .form {
    display: grid;
    gap: var(--sp-2);
    padding: 12px;
    border-radius: var(--r-md);
    background: var(--surface-2);
  }

  .form label {
    display: grid;
    gap: 4px;
    font-size: var(--fs-sm);
    font-weight: 650;
  }

  .form input {
    min-width: 0;
    padding: 10px 12px;
    border: 1px solid var(--line);
    border-radius: var(--r-md);
    background: var(--surface);
    color: var(--ink);
    font: inherit;
    font-size: 16px;
  }

  .pill,
  .icon {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 36px;
    padding: 6px 12px;
    border: 0;
    border-radius: 999px;
    background: var(--surface-3);
    color: var(--ink-2);
    font: inherit;
    font-size: var(--fs-sm);
    font-weight: 650;
    cursor: pointer;
  }

  .icon {
    padding: 8px;
  }

  .pill.on,
  .icon.on {
    background: var(--warm-soft);
    color: var(--warm-ink);
    box-shadow: inset 0 0 0 2px var(--warm);
  }

  .btn.danger {
    background: var(--bad, #b3261e);
    color: #fff;
  }

  /* It scrolls within its parent, never widens it. */
  .strip {
    min-width: 0;
    max-width: 100%;
    display: flex;
    gap: var(--sp-2);
    overflow-x: auto;
    padding: 2px 2px 6px;
    scrollbar-width: thin;
    scroll-snap-type: x proximity;
  }

  .look {
    all: unset;
    box-sizing: border-box;
    flex: none;
    display: grid;
    justify-items: center;
    align-content: start;
    gap: 6px;
    width: 76px;
    padding: 8px 4px;
    border-radius: var(--r-md);
    background: var(--surface-2);
    cursor: pointer;
    scroll-snap-align: start;
  }

  .look:focus-visible,
  .pill:focus-visible,
  .icon:focus-visible {
    outline: 3px solid var(--cool);
    outline-offset: 2px;
  }

  .look.on {
    background: var(--warm-soft);
    box-shadow: inset 0 0 0 2px var(--warm);
  }

  .swatch {
    width: 38px;
    height: 38px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    color: #fff;
    box-shadow: inset 0 0 0 1px rgb(0 0 0 / 12%);
  }

  .swatch :global(svg) {
    filter: drop-shadow(0 1px 1px rgb(0 0 0 / 45%));
  }

  .swatch.pale {
    color: #4a3b22;
  }

  .swatch.pale :global(svg) {
    filter: none;
  }

  .name {
    max-width: 100%;
    font-size: 12px;
    font-weight: 600;
    text-align: center;
    line-height: 1.2;
    overflow-wrap: anywhere;
    color: var(--ink-2);
  }
</style>
