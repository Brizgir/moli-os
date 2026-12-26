<script>
  import { onMount } from 'svelte';
  import { home, note } from '../lib/home.svelte.js';
  import { t } from '../../lib/i18n.svelte.js';
  import Icon from './Icon.svelte';

  /** « Messages sur Telegram » : a person gives the bot's token, then opens a
   *  link on their phone; Moli writes to whoever sent the link's code back. */
  let state = $state(null);
  let open = $state(false);
  let busy = $state(false);
  let sure = $state(false);
  let token = $state('');

  async function load() {
    try {
      const res = await fetch('/api/telegram');
      if (res.ok) state = await res.json();
    } catch {
      /* the card keeps what it showed */
    }
  }
  onMount(() => {
    load();
    // The rest happens on the phone: the card follows it.
    const timer = setInterval(() => open && !document.hidden && load(), 3000);
    return () => clearInterval(timer);
  });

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
        home.held = { label: t('systeme.telegram.titre'), reason: 'ton code', custom: () => send(method, path, body, after) };
        return;
      }
      const answer = await res.json().catch(() => null);
      if (!res.ok) throw new Error(answer?.error ?? res.statusText);
      state = answer;
      after?.();
    } catch (e) {
      note(t('systeme.telegram.erreur', { message: e.message }), 'error');
    } finally {
      busy = false;
    }
  }

  const save = () =>
    send('PUT', '/api/telegram/token', { token: token.trim() }, () => {
      token = '';
      setTimeout(load, 1200); // the bot's name comes with its first answer
    });
  const pair = () => send('POST', '/api/telegram/pair');
  const forget = () =>
    send('POST', '/api/telegram/forget', undefined, () => {
      sure = false;
      note(t('systeme.telegram.oublie'), 'info');
    });
</script>

{#if state}
  <section class="telegram">
    <div class="row">
      <span class="ico" class:on={state.chats > 0 && !state.problem}><Icon name="bell" size={18} /></span>
      <div class="text">
        <b>{t('systeme.telegram.titre')}</b>
        <span class="muted">
          {#if !state.available}{t('systeme.telegram.sans_coffre')}
          {:else if state.problem}{t('systeme.telegram.probleme', { message: state.problem })}
          {:else if !state.token}{t('systeme.telegram.eteint')}
          {:else if !state.bot}{t('systeme.telegram.demarre')}
          {:else if !state.chats}{t('systeme.telegram.personne')}
          {:else}{t('systeme.telegram.en_route', { count: state.chats, bot: state.bot })}{/if}
        </span>
      </div>
      {#if state.available}
        <button class="btn" class:primary={!state.token && !open} aria-expanded={open} onclick={() => (open = !open)}>{open ? t('systeme.telegram.fermer') : t('systeme.telegram.regler')}</button>
      {/if}
    </div>

    {#if open && state.available}
      {#if !state.token || state.problem}
        <form class="part" onsubmit={(e) => (e.preventDefault(), save())} autocomplete="off">
          <p>{t('systeme.telegram.etape_bot')}</p>
          <label>{t('systeme.telegram.jeton')}<input bind:value={token} type="password" spellcheck="false" autocomplete="new-password" /></label>
          <div class="acts"><button class="btn primary" disabled={busy || !token.trim()}>{t('systeme.telegram.enregistrer')}</button></div>
          <small class="muted">{t('systeme.telegram.code_demande')}</small>
        </form>
      {:else if state.bot}
        <div class="part">
          {#if state.link}
            <p>{t('systeme.telegram.etape_lien')}</p>
            <div class="acts"><a class="btn primary" href={state.link} target="_blank" rel="noopener noreferrer">{t('systeme.telegram.ouvrir')}</a></div>
            <small class="muted">{t('systeme.telegram.duree')}</small>
          {:else}
            <div class="acts"><button class="btn primary" disabled={busy} onclick={pair}>{state.chats ? t('systeme.telegram.ajouter_autre') : t('systeme.telegram.ajouter')}</button></div>
            <small class="muted">{t('systeme.telegram.usage')}</small>
          {/if}
        </div>
      {/if}

      {#if state.token}
        <div class="acts end">
          {#if sure}
            <span>{t('systeme.telegram.oublier_sur')}</span>
            <button class="btn danger" disabled={busy} onclick={forget}>{t('systeme.telegram.oublier_oui')}</button>
            <button class="btn" onclick={() => (sure = false)}>{t('systeme.telegram.annuler')}</button>
          {:else}
            <button class="btn" disabled={busy} onclick={() => (sure = true)}>{t('systeme.telegram.oublier')}</button>
          {/if}
        </div>
      {/if}
    {/if}
  </section>
{/if}

<style>
  .telegram {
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
    gap: 10px;
  }

  .part p {
    margin: 0;
    font-size: var(--fs-sm);
  }

  label {
    display: grid;
    gap: var(--sp-1);
    font-size: var(--fs-xs);
    font-weight: 650;
    color: var(--ink-2);
  }

  input {
    font: inherit;
    font-size: var(--fs-base);
    min-height: 44px;
    padding: 9px 12px;
    border-radius: var(--r-sm);
    border: 1px solid var(--line);
    background: var(--surface);
    color: var(--ink);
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
    display: inline-grid;
    place-items: center;
    border: 0;
    border-radius: 999px;
    min-height: 44px;
    padding: 9px 16px;
    font: inherit;
    font-weight: 650;
    text-decoration: none;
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
