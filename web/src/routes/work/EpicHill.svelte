<script lang="ts">
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import type { Hill } from '../../lib/types';
  import HillChart from '../shared/HillChart.svelte';

  /** CER-493: this epic's dot on the hill, one line. */
  let { id }: { id: string } = $props();
  let hills = $state<Hill[]>([]);
  $effect(() => {
    const want = id;
    void live.home?.seq;
    api.hill(want).then((h) => want === id && (hills = h ? [h] : []), () => (hills = []));
  });
</script>

<HillChart {hills} compact />
