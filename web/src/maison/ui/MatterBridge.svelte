<script>
  import { onMount } from 'svelte';
  import { home, note } from '../lib/home.svelte.js';
  import { t } from '../../lib/i18n.svelte.js';
  import Icon from './Icon.svelte';

  /** « Parler à Alexa » : Moli as a Matter bridge. A person ticks what the
   *  home's voice assistant may command, then gives it the pairing code. */
  let state = $state(null);
  let open = $state(false);
  let busy = $state(false);
  let sure = $state(false);

  async function load() {
    try {
      const res = await fetch('/api/matter');
      if (res.ok) state = await res.json();
    } catch {
      /* the card keeps what it showed */
    }
  }
  onMount(() => {
    load();
    // The pairing happens on the assistant's side: the card follows it.
    const timer = setInterval(() => (open || state?.enabled) && !document.hidden && load(), 3000);
    return () => clearInterval(timer);
  });

  const chosen = $derived((state?.devices ?? []).filter((d) => d.exposed));
  const rooms = $derived.by(() => {
    const by = new Map();
    for (const d of state?.devices ?? []) {
      const room = d.room || t('systeme.matter.sans_piece');
      by.set(room, [...(by.get(room) ?? []), d]);
    }
    return [...by];
  });
  const KINDS = { light: 'lumiere', plug: 'prise', shutter: 'volet' };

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
        home.held = { label: t('systeme.matter.titre'), reason: 'ton code', custom: () => send(method, path, body, after) };
        await load(); // a box just ticked goes back until the code is typed
        return;
      }
      const answer = await res.json().catch(() => null);
      if (!res.ok) throw new Error(answer?.error ?? res.statusText);
      if (answer) state = answer;
      after?.();
    } catch (e) {
      note(t('systeme.matter.erreur', { message: e.message }), 'error');
      await load();
    } finally {
      busy = false;
    }
  }

  const toggle = () => send('PUT', '/api/matter', { enabled: !state.enabled }, () => (open = state.enabled));
  const tick = (id, on) => {
    const devices = chosen.map((d) => d.id).filter((d) => d !== id);
    send('PUT', '/api/matter', { devices: on ? [...devices, id] : devices });
  };
  // Asked again once the bridge has opened its door: the code comes with it.
  const pair = () => send('POST', '/api/matter/pair', undefined, () => setTimeout(load, 600));
  const forget = () =>
    send('POST', '/api/matter/forget', undefined, () => {
      sure = false;
      note(t('systeme.matter.oublie'), 'info');
    });
</script>

{#if state}
  <section class="bridge">
    <div class="row">
      <span class="ico" class:on={state.running}><Icon name="mic" size={18} /></span>
      <div class="text">
        <b>{t('systeme.matter.titre')}</b>
        <span class="muted">
          {#if !state.available}{t('systeme.matter.sans_coffre')}
          {:else if !state.enabled}{t('systeme.matter.eteint')}
          {:else if state.problem}{t('systeme.matter.probleme', { message: state.problem })}
          {:else if !state.running}{t('systeme.matter.demarre')}
          {:else}{t('systeme.matter.en_route', { count: chosen.length })}{/if}
        </span>
      </div>
      {#if state.available}
        {#if state.enabled}
          <button class="btn" aria-expanded={open} onclick={() => (open = !open)}>{open ? t('systeme.matter.fermer') : t('systeme.matter.choisir')}</button>
        {:else}
          <button class="btn primary" disabled={busy} onclick={toggle}>{t('systeme.matter.activer')}</button>
        {/if}
      {/if}
    </div>

    {#if open && state.enabled}
      <div class="part">
        <b>{t('systeme.matter.appareils')}</b>
        <small class="muted">{t('systeme.matter.appareils_aide')}</small>
        {#each rooms as [room, devices] (room)}
          <fieldset>
            <legend>{room}</legend>
            {#each devices as d (d.id)}
              <label class:refused={d.refused}>
                <input type="checkbox" checked={d.exposed} disabled={busy || !!d.refused} onchange={(e) => tick(d.id, e.currentTarget.checked)} />
                <span>{d.name}</span>
                <small class="muted">{d.refused ? t('systeme.matter.protege') : t(`systeme.matter.${KINDS[d.kind]}`)}</small>
              </label>
            {/each}
          </fieldset>
        {:else}
          <p class="muted">{t('systeme.matter.aucun')}</p>
        {/each}
      </div>

      <div class="part">
        <b>{state.paired ? t('systeme.matter.associe') : t('systeme.matter.pas_associe')}</b>
        {#if state.pairing && state.code}
          <span class="muted">{t('systeme.matter.code')}</span>
          <output class="code num">{state.code}</output>
          <p>{t('systeme.matter.etapes')}</p>
          <small class="muted">{t('systeme.matter.duree')}</small>
        {:else}
          <div class="acts">
            <button class="btn primary" disabled={busy || !state.running || !chosen.length} onclick={pair}>{state.paired ? t('systeme.matter.associer_autre') : t('systeme.matter.associer')}</button>
          </div>
          <small class="muted">{t('systeme.matter.code_demande')}</small>
        {/if}
      </div>

      <div class="acts end">
        {#if sure}
          <span>{t('systeme.matter.oublier_sur')}</span>
          <button class="btn danger" disabled={busy} onclick={forget}>{t('systeme.matter.oublier_oui')}</button>
          <button class="btn" onclick={() => (sure = false)}>{t('systeme.matter.annuler')}</button>
        {:else}
          {#if state.paired}<button class="btn" disabled={busy} onclick={() => (sure = true)}>{t('systeme.matter.oublier')}</button>{/if}
          <button class="btn" disabled={busy} onclick={toggle}>{t('systeme.matter.desactiver')}</button>
        {/if}
      </div>
    {/if}
  </section>
{/if}

<style>
  .bridge {
    display: grid;
    gap: 16px;
    padding: 16px 18px;
    border-radius: var(--r-md);
    background: var(--surface-2);
  }

  .row {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    flex-wrap: wrap;
  }

  .ico {
    width: 36px;
    height: 36px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: var(--surface);
    color: var(--ink-2);
  }

  .ico.on {
    color: var(--good);
  }

  .text {
    display: grid;
    gap: 2px;
    flex: 1;
    min-width: 220px;
  }

  .text .muted {
    font-size: var(--fs-sm);
  }

  .part {
    display: grid;
    gap: 8px;
  }

  .part p {
    margin: 0;
    font-size: var(--fs-sm);
  }

  fieldset {
    border: 0;
    margin: 0;
    padding: 0;
    display: grid;
  }

  legend {
    padding: 6px 0 2px;
    font-size: var(--fs-xs);
    font-weight: 650;
    color: var(--ink-2);
  }

  label {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 44px;
    border-bottom: 1px solid var(--line);
    cursor: pointer;
  }

  label span {
    flex: 1;
  }

  label.refused {
    opacity: 0.55;
    cursor: default;
  }

  input {
    width: 20px;
    height: 20px;
    accent-color: var(--warm);
  }

  .code {
    font-size: 1.7rem;
    font-weight: 700;
    letter-spacing: 0.04em;
  }

  .acts {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px;
  }

  .acts.end {
    justify-content: flex-end;
  }

  .btn {
    border: 0;
    border-radius: 999px;
    min-height: 44px;
    padding: 9px 16px;
    font: inherit;
    font-weight: 650;
    background: var(--surface);
    color: var(--ink);
    cursor: pointer;
  }

  .btn.primary {
    background: var(--warm);
    color: #fff;
  }

  .btn.danger {
    background: var(--bad, #b3261e);
    color: #fff;
  }

  .btn:disabled {
    opacity: 0.5;
    cursor: default;
  }
</style>
