<script>
  import { onMount } from 'svelte';
  import Maison from './maison/Maison.svelte';
  import Atelier from './Atelier.svelte';
  import { watchPress } from './lib/press.js';

  // Two faces, one hub: « Maison » for the family (default), « Atelier »
  // for tinkering with every device. Routes live in the hash.
  const read = () => location.hash.replace(/^#\/?/, '');
  let route = $state(read());
  // Where the person is going: the menu shows it at once, the page follows
  // when that is on the screen (building one takes a phone a while).
  let going = $state(read());

  function painted(then) {
    if (document.hidden) return then();
    let done = false;
    const once = () => {
      if (!done) then();
      done = true;
    };
    requestAnimationFrame(() => setTimeout(once));
    setTimeout(once, 100); // a window that draws nothing
  }

  onMount(() => {
    const update = () => {
      const next = read();
      going = next;
      painted(() => {
        if (going === next) route = next;
      });
    };
    addEventListener('hashchange', update);
    return () => removeEventListener('hashchange', update);
  });

  onMount(() => watchPress());
</script>

{#if route === 'atelier' || route.startsWith('atelier/')}
  <Atelier />
{:else}
  <Maison {route} {going} />
{/if}
