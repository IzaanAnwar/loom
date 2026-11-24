<script lang="ts">
  import { api } from '../../lib/api';
  import type { Hill } from '../../lib/types';
  import HillChart from '../shared/HillChart.svelte';

  /** CER-493: this epic's dot on the hill. */
  let { id }: { id: string } = $props();
  let hills = $state<Hill[]>([]);
  $effect(() => {
    const want = id;
    api
      .hills()
      .then((all) => {
        if (want === id) hills = all.filter((h) => h.work_id === id);
      })
      .catch(() => {
        hills = [];
      });
  });
</script>

<HillChart {hills} />
