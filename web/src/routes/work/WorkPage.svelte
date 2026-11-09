<script lang="ts">
  import PageHeader from '../../shell/PageHeader.svelte';
  import { live } from '../../lib/live.svelte';
  import { link } from '../../lib/router.svelte';
  import ItemView from './ItemView.svelte';

  let { id }: { id: string } = $props();
  const title = $derived(live.details.get(id)?.work.title);
</script>

<main class="page">
  <PageHeader title={id} icon="board" sub={title}>
    <a class="btn ghost small" href="/board" onclick={link}>Board</a>
  </PageHeader>
  <ItemView {id} />
</main>

<style>
  .page {
    container-type: inline-size;
    display: flex;
    flex-direction: column;
    min-height: 100%;
  }
  .page > :global(.item) {
    flex: 1;
  }
</style>
