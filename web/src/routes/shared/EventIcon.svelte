<script lang="ts">
  import { KIND_ICON, eventKind } from '../../lib/events';

  let { type }: { type: string } = $props();

  const kind = $derived(eventKind(type));
</script>

<svg class="ev-icon {kind}" viewBox="0 0 16 16" width="12" height="12" aria-hidden="true"><path d={KIND_ICON[kind]} /></svg>

<style>
  .ev-icon {
    flex: none;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.5;
    stroke-linecap: round;
    stroke-linejoin: round;
    color: var(--muted);
  }
  .run {
    color: var(--primary);
  }
  .decision {
    color: var(--warning-ink);
  }
  .evidence {
    color: var(--success-ink);
  }
</style>
