<script>
  import Icon from '../ui/Icon.svelte';
  import { CATALOG, PORT_LABEL, isTrigger, nodeText } from '../lib/auto.svelte.js';
  import { outline } from '../lib/graph-steps.js';
  import { t } from '../../lib/i18n.svelte.js';

  /** The automation as a list, every word of it: what a phone shows, where
   *  the drawing has room for one step. A tap opens the step's settings. */
  let { graph, statuses = {}, live = {}, problems = new Set(), onpick } = $props();

  const rows = $derived(outline(graph, isTrigger));
</script>

<ol class="steps" aria-label={t('automatismes.editeur.etapes')}>
  {#each rows as r, i (i)}
    {@const meta = CATALOG[r.node.type] ?? { family: 'action', label: r.node.type, icon: 'info' }}
    <li style:--in={Math.min(r.depth, 3)}>
      {#if r.port}<span class="port {r.port}">{PORT_LABEL[r.port]}</span>{/if}
      {#if r.again}
        <button class="again" onclick={() => onpick?.(r.node)}>{t('automatismes.liste_etapes.rejoint', { n: r.n })}</button>
      {:else}
        <button class="step {meta.family} {statuses[r.node.id] ?? ''}" class:live={live[r.node.id]} class:problem={problems.has(r.node.id)} onclick={() => onpick?.(r.node)}>
          <span class="tile"><Icon name={meta.icon} size={20} /></span>
          <span class="text">
            <b>{r.n}. {meta.short ?? meta.label}</b>
            <span>{nodeText(r.node)}</span>
            {#if r.loose}<em>{t('automatismes.liste_etapes.isolee')}</em>{/if}
          </span>
        </button>
      {/if}
    </li>
  {/each}
</ol>

<style>
  .steps {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--sp-2);
    margin: 0;
    padding: 0;
    list-style: none;
  }

  li {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--sp-1);
    margin-left: calc(var(--in) * var(--sp-4));
  }

  button {
    border: 0;
    font: inherit;
    text-align: left;
    color: var(--ink);
    cursor: pointer;
  }

  .step {
    display: flex;
    align-items: flex-start;
    gap: var(--sp-3);
    min-height: 44px;
    padding: var(--sp-3);
    border-radius: var(--r-sm);
    background: var(--surface);
    box-shadow: var(--shadow);
    --fam: var(--ink-3);
  }

  .trigger {
    --fam: #e9a23b;
  }

  .logic {
    --fam: #4b74f2;
  }

  .action {
    --fam: #2c9a88;
  }

  .notify {
    --fam: #b05fd8;
  }

  .moli {
    --fam: #ef7f5a;
  }

  .tile {
    flex: none;
    display: grid;
    place-items: center;
    width: 36px;
    height: 36px;
    border-radius: 12px;
    background: color-mix(in srgb, var(--fam) 16%, var(--surface));
    color: var(--fam);
  }

  .text {
    display: grid;
    gap: 2px;
    min-width: 0;
    font-size: var(--fs-md);
    color: var(--ink-2);
    overflow-wrap: anywhere;
  }

  .text b {
    font-weight: 700;
    color: var(--ink);
  }

  .text em {
    font-style: normal;
    color: var(--alert);
  }

  /* The last run: what it went through, what failed, where it waits. */
  .done,
  .yes,
  .no,
  .simulated,
  .timeout {
    outline: 2px solid var(--good);
  }

  .live,
  .waiting {
    outline: 2px solid var(--cool);
  }

  .failed,
  .problem {
    outline: 2px solid var(--alert);
  }

  .port {
    justify-self: start;
    padding: 2px var(--sp-3);
    border-radius: 999px;
    background: var(--good-soft);
    color: var(--good);
    font-size: var(--fs-xs);
    font-weight: 700;
    outline: none;
  }

  .port.no,
  .port.timeout {
    background: var(--alert-soft);
    color: var(--alert);
  }

  .again {
    justify-self: start;
    min-height: 32px;
    padding: 0 var(--sp-3);
    border-radius: 999px;
    background: var(--surface-2);
    color: var(--ink-2);
    font-size: var(--fs-sm);
  }
</style>
