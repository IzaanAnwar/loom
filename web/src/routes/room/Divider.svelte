<script lang="ts">
  import { clock } from '../../lib/clock.svelte';
  import { dayLabel } from './room';

  /** A line across a message stream: where a new day starts (`at`), or where the unread messages begin (`unread`). */
  let { at, unread = false }: { at?: string; unread?: boolean } = $props();
  const label = $derived(unread ? 'New' : at ? dayLabel(at, clock.now) : '');
</script>

<div class="line" class:unread role="separator" aria-label={unread ? 'New since you last read' : label}><span>{label}</span></div>

<style>
  .line {
    display: flex;
    align-items: center;
    gap: var(--s3);
    margin: var(--s3) var(--s4) var(--s1);
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: 600;
  }
  .line::before,
  .line::after {
    content: '';
    flex: 1;
    border-top: 1px solid var(--line);
  }
  .unread {
    margin: var(--s2) var(--s4);
    color: var(--accent-ink);
  }
  .unread::before {
    display: none;
  }
  .unread::after {
    border-top-color: var(--accent);
  }
</style>
