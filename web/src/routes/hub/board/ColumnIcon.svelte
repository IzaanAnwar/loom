<script lang="ts">
  import type { Column } from '../../../lib/hub-types';
  import StatusIcon from '../../../lib/icons/StatusIcon.svelte';
  import { COLUMN_LABEL } from '../hub.svelte';

  /** A hub column as the laptop board's status shape, so both boards read the same. */
  let { column }: { column: Column } = $props();
  const STATE = { shaping: 'todo', building: 'in_progress', waiting: 'awaiting_owner', on_qa: 'in_review', verified: 'done', shipped: 'done' } as const;
</script>

<StatusIcon state={STATE[column]} label={COLUMN_LABEL[column]} />
