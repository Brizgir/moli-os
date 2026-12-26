<script>
  import { device, value, act, nameOf, num, reachable } from '../lib/home.svelte.js';
  import { takes } from '../lib/covers.js';
  import { t } from '../../lib/i18n.svelte.js';
  import Icon from './Icon.svelte';

  /** A shutter on its own page: a window with the shutter where it is, its
   *  orders, and a slider when it can stop anywhere (100 % is open). One
   *  that never says where it is (Somfy RTS) has its buttons only. */
  let { id } = $props();

  const d = $derived(device(id));
  const label = $derived(nameOf(id));
  const ok = $derived(reachable(id));
  const moving = $derived(value(id, 'moving') === true);
  const pos = $derived(value(id, 'percent_control'));
  const open = $derived(pos != null ? pos > 0 : value(id, 'open'));
  const settable = $derived(d?.points.some((p) => p.key === 'percent_control' && p.access?.write));
  const lowBattery = $derived(value(id, 'battery_low') === true);

  let dragging = $state(null);
  const shown = $derived(dragging ?? pos ?? (open === false ? 0 : 100));

  const state = $derived(
    !ok
      ? t('maison.volets.injoignable')
      : dragging != null
        ? t('commun.volet.ouvert_a', { pct: num(dragging) })
        : moving
          ? t('maison.volets.en_mouvement')
          : open == null
            ? t('maison.volets.inconnu')
            : !open
              ? t('maison.volets.ferme')
              : pos != null && pos < 100
                ? t('commun.volet.ouvert_a', { pct: num(pos) })
                : t('maison.volets.ouvert'),
  );

  // [command sent to the device, catalogue key of its button, icon]
  const BUTTONS = [
    ['open', 'commun.volet.ouvrir', 'arrow-up'],
    ['stop', 'commun.volet.stop', 'stop'],
    ['close', 'commun.volet.fermer', 'arrow-down'],
  ];
  const send = (word, key) => act(`${id}/control`, word, t('commun.action', { label, action: t(key).toLowerCase() }));

  function commit(e) {
    const to = Number(e.currentTarget.value);
    dragging = null;
    act(`${id}/percent_control`, to, label);
  }
</script>

<article class="shutter" class:dim={!ok} class:moving>
  <div class="top">
    <div class="window" aria-hidden="true"><span class="blind" class:blur={open == null} style:height="{100 - shown}%"></span></div>
    <div class="what">
      <b>{label}</b>
      <span class="state">{state}</span>
      {#if lowBattery}<span class="low"><Icon name="alert" size={14} />{t('maison.volets.pile_faible')}</span>{/if}
    </div>
    {#if takes(d, 'my')}
      <button class="fav" onclick={() => send('my', 'commun.volet.favorite')} disabled={!ok}>{t('commun.volet.favorite')}</button>
    {/if}
  </div>
  {#if settable}
    <input
      type="range"
      min="0"
      max="100"
      step="5"
      value={shown}
      disabled={!ok}
      aria-label={t('maison.volets.ouverture', { label })}
      oninput={(e) => (dragging = Number(e.currentTarget.value))}
      onchange={commit} />
  {/if}
  <div class="orders">
    {#each BUTTONS.filter(([word]) => takes(d, word)) as [word, key, icon] (word)}
      <button onclick={() => send(word, key)} disabled={!ok} aria-label={t('commun.action', { label, action: t(key) })}>
        <Icon name={icon} size={18} />{t(key)}
      </button>
    {/each}
  </div>
</article>

<style>
  .shutter {
    display: grid;
    align-content: start;
    gap: var(--sp-3);
    padding: var(--sp-4);
    border-radius: var(--r-md);
    background: var(--surface-2);
    min-width: 0;
  }

  .shutter.dim {
    opacity: 0.55;
  }

  .top {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    min-width: 0;
  }

  /* A window: the light behind, the blind down as far as it is. */
  .window {
    flex: none;
    width: 46px;
    height: 54px;
    box-sizing: border-box;
    border: 3px solid var(--surface-3);
    border-radius: 8px;
    overflow: hidden;
    background: color-mix(in srgb, var(--warm) 45%, var(--surface));
  }

  .blind {
    display: block;
    background: repeating-linear-gradient(var(--ink-3) 0 5px, var(--surface-3) 5px 7px);
    transition: height 0.6s var(--ease);
  }

  .blind.blur {
    opacity: 0.35;
  }

  .moving .window {
    border-color: var(--cool);
  }

  .what {
    flex: 1;
    display: grid;
    gap: 2px;
    min-width: 0;
  }

  .what b {
    font-size: var(--fs-base);
    font-weight: 650;
    overflow-wrap: anywhere;
  }

  .state {
    font-size: var(--fs-sm);
    color: var(--ink-3);
  }

  .moving .state {
    color: var(--cool);
    font-weight: 650;
  }

  .low {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    font-size: var(--fs-xs);
    color: var(--alert);
  }

  input {
    width: 100%;
    height: 28px;
    margin: 0;
    accent-color: var(--cool);
  }

  .orders {
    display: grid;
    grid-auto-flow: column;
    grid-auto-columns: minmax(0, 1fr);
    gap: var(--sp-2);
  }

  button {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    min-height: 44px;
    padding: 0 var(--sp-2);
    border: 0;
    border-radius: 999px;
    background: var(--surface);
    color: var(--ink);
    font: inherit;
    font-size: var(--fs-sm);
    font-weight: 650;
    box-shadow: var(--shadow);
    cursor: pointer;
  }

  button:disabled {
    cursor: default;
  }

  .fav {
    flex: none;
    padding: 0 var(--sp-3);
  }
</style>
