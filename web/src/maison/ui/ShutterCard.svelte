<script>
  import { device, value, nameOf, roomOf, num, reachable } from '../lib/home.svelte.js';
  import { takes } from '../lib/covers.js';
  import { motionOf, send as order } from '../lib/shutters.svelte.js';
  import { viewOf } from '../lib/shutter-motion.js';
  import { t } from '../../lib/i18n.svelte.js';
  import Icon from './Icon.svelte';
  import ShutterWindow from './ShutterWindow.svelte';

  /** A shutter on its own page: a window with the shutter where it is (it
   *  follows the motor on its way), its orders, and, when it can stop
   *  anywhere (100 % is open), a slider and a handle to pull it by. One that
   *  never says where it is (Somfy RTS) has its buttons only.
   *  `light`: the light outside (`lightNow`). */
  let { id, light } = $props();

  const d = $derived(device(id));
  const label = $derived(nameOf(id));
  const ok = $derived(reachable(id));
  const motion = $derived(motionOf(id));
  const moving = $derived(motion.moving);
  const pos = $derived(value(id, 'percent_control'));
  const open = $derived(pos != null ? pos > 0 : value(id, 'open'));
  const settable = $derived(d?.points.some((p) => p.key === 'percent_control' && p.access?.write));
  const lowBattery = $derived(value(id, 'battery_low') === true);

  let dragging = $state(null);
  const shown = $derived(dragging ?? (motion.at != null ? Math.round(motion.at) : open == null ? null : open ? 100 : 0));

  const state = $derived(
    !ok
      ? t('maison.volets.injoignable')
      : dragging != null
        ? t('commun.volet.ouvert_a', { pct: num(dragging) })
        : moving
          ? motion.to != null && motion.to < shown
            ? t('maison.volets.se_ferme', { pct: num(shown) })
            : motion.to != null && motion.to > shown
              ? t('maison.volets.s_ouvre', { pct: num(shown) })
              : t('maison.volets.en_mouvement')
          : motion.stuck
            ? t('maison.volets.arrete_avant', { pct: num(pos) })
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
  const send = (word, key) => order(id, 'control', word, t('commun.action', { label, action: t(key).toLowerCase() }));

  function commit(to) {
    dragging = null;
    order(id, 'percent_control', to, label);
  }

  // Pulled by its handle, never by the window itself: a finger scrolling the
  // page over it must not move a shutter. Let go where it was taken: nothing
  // is sent.
  let frame = $state();
  let grip = null;

  function grab(e) {
    if (e.button) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    grip = { y: e.clientY, from: shown };
  }

  function pull(e) {
    if (!grip) return;
    const to = grip.from - ((e.clientY - grip.y) / frame.clientHeight) * 100;
    dragging = Math.min(100, Math.max(0, Math.round(to / 5) * 5));
  }

  function release() {
    if (grip && dragging != null && Math.abs(dragging - grip.from) >= 5) commit(dragging);
    drop();
  }

  function drop() {
    grip = null;
    dragging = null;
  }
</script>

<article class="shutter" class:dim={!ok} class:moving class:stuck={motion.stuck} id="volet-{id}">
  <div class="frame" bind:this={frame}>
    <ShutterWindow at={shown} view={viewOf(label, roomOf(d))} {light} {moving} stuck={motion.stuck} held={dragging != null} />
    {#if settable && ok && shown != null}
      <span
        class="handle"
        class:held={dragging != null}
        style:bottom="calc((100% - 12px) * {shown / 100})"
        aria-hidden="true"
        onpointerdown={grab}
        onpointermove={pull}
        onpointerup={release}
        onpointercancel={drop}><i></i></span>
    {/if}
  </div>
  <div class="top">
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
      value={shown ?? 100}
      disabled={!ok}
      aria-label={t('maison.volets.ouverture', { label })}
      oninput={(e) => (dragging = Number(e.currentTarget.value))}
      onchange={(e) => commit(Number(e.currentTarget.value))} />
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
    scroll-margin-top: var(--sp-6);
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

  .frame {
    position: relative;
    aspect-ratio: 16 / 9;
    border-radius: var(--r-sm);
  }

  /* What a finger takes: wider than the bar it shows, and kept inside the
     window when the shutter is all the way up. */
  .handle {
    position: absolute;
    left: 50%;
    display: grid;
    place-items: center;
    width: 120px;
    height: 44px;
    margin: 0 0 -19px -60px;
    cursor: ns-resize;
    touch-action: none;
  }

  .handle i {
    width: 44px;
    height: 6px;
    border-radius: 999px;
    background: #fff;
    box-shadow: 0 1px 4px rgb(0 0 0 / 45%);
    transition: width var(--dur);
  }

  .handle.held i {
    width: 72px;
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

  .stuck .state {
    color: var(--alert);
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
