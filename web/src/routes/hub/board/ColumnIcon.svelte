<script lang="ts">
  import type { Column } from '../../../lib/hub-types';
  import StatusIcon from '../../../lib/icons/StatusIcon.svelte';
  import Icon from '../../../lib/icons/Icon.svelte';
  import { COLUMN_LABEL } from '../hub.svelte';

  /** A hub column as the laptop board's status shape, so both boards read the same; Shipped is the rocket. */
  let { column }: { column: Column } = $props();
  const STATE = { shaping: 'todo', building: 'in_progress', waiting: 'awaiting_owner', on_qa: 'in_review', verified: 'done' } as const;
</script>

{#if column === 'shipped'}<span class="shipped"><Icon name="rocket" size={14} label={COLUMN_LABEL.shipped} /></span>{:else}<StatusIcon state={STATE[column]} label={COLUMN_LABEL[column]} />{/if}

<style>
  .shipped {
    display: inline-flex;
    color: var(--green-ink);
  }
</style>
