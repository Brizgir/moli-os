<script module>
  import balconJour from '../vues/balcon-jour.webp';
  import balconNuit from '../vues/balcon-nuit.webp';
  import campagneJour from '../vues/campagne-jour.webp';
  import campagneNuit from '../vues/campagne-nuit.webp';
  import jardinJour from '../vues/jardin-jour.webp';
  import jardinNuit from '../vues/jardin-nuit.webp';
  import rueJour from '../vues/rue-jour.webp';
  import rueNuit from '../vues/rue-nuit.webp';

  const VIEWS = {
    balcon: [balconJour, balconNuit],
    campagne: [campagneJour, campagneNuit],
    jardin: [jardinJour, jardinNuit],
    rue: [rueJour, rueNuit],
  };
</script>

<script>
  /** A window and its shutter: the view behind in the light of the hour, the
   *  slats down as far as it is (`at`, 0 closed; null: unknown). Only a
   *  picture: whatever is said of it is written beside. */
  let { at, view = 'campagne', light, moving = false, stuck = false, held = false } = $props();

  const pictures = $derived(VIEWS[view]);
</script>

<span class="window" class:moving class:stuck aria-hidden="true">
  {#if light.night < 1}<img src={pictures[0]} alt="" />{/if}
  {#if light.night > 0}<img src={pictures[1]} alt="" style:opacity={light.night} />{/if}
  <span class="dusk" style:opacity={light.dusk * 0.55}></span>
  <span class="blind" class:unknown={at == null} class:held style:transform="translateY(-{at ?? 50}%)"></span>
</span>

<style>
  .window {
    position: relative;
    display: block;
    width: 100%;
    height: 100%;
    box-sizing: border-box;
    border: var(--frame, 4px) solid var(--surface-3);
    border-radius: inherit;
    overflow: hidden;
    background: var(--surface-3);
    transition: border-color var(--dur);
  }

  .moving {
    border-color: var(--cool);
  }

  .stuck {
    border-color: var(--alert);
  }

  img,
  .dusk,
  .blind {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
  }

  img {
    object-fit: cover;
    transition: opacity 1s;
  }

  .dusk {
    background: linear-gradient(#e0713f, #f0a53a 70%);
    mix-blend-mode: soft-light;
  }

  /* The slats come down with the shutter, its end bar first. */
  .blind {
    box-sizing: border-box;
    border-bottom: var(--bar, 7px) solid #5a6170;
    background: repeating-linear-gradient(to top, #b9bfca 0 var(--slat, 11px), #868d9b var(--slat, 11px) calc(var(--slat, 11px) + 2px));
    transition: transform 0.6s var(--ease);
  }

  .moving .blind {
    transition: transform 0.25s linear;
  }

  .blind.held {
    transition: none;
  }

  .blind.unknown {
    opacity: 0.4;
  }

  :global(.maison[data-theme='night']) .blind {
    border-bottom-color: #2b303b;
    background: repeating-linear-gradient(to top, #6d7484 0 var(--slat, 11px), #474d5a var(--slat, 11px) calc(var(--slat, 11px) + 2px));
  }
</style>
