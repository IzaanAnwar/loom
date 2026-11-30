<script lang="ts">
  import { link, navigate, workPath } from '../lib/router.svelte';
  import { ui } from '../lib/ui.svelte';
  import Icon from '../lib/icons/Icon.svelte';
  import ItemView from '../routes/work/ItemView.svelte';
  import SidePanel from './SidePanel.svelte';

  /** The item in a right-side panel over the page; Esc or the close button puts the page back. */
  let { id }: { id: string } = $props();

  function full(e: MouseEvent) {
    link(e);
    if (e.defaultPrevented) return;
    navigate(workPath(id));
  }
</script>

<SidePanel label="{id} details" onclose={() => ui.closePeek()} data-peek={id}>
  {#snippet actions()}
    <a class="btn ghost small" href={workPath(id)} onclick={full} title="Open the full page"><Icon name="external" size={13} />Open</a>
  {/snippet}
  {#snippet hint()}<kbd>J</kbd><kbd>K</kbd> next · <kbd>Esc</kbd> close{/snippet}
  {#key id}<ItemView {id} mode="peek" />{/key}
</SidePanel>
