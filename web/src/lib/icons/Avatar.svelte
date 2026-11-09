<script lang="ts">
  /** A person by initials; an agent or a session as a small square glyph, so people and agents never look alike. */
  let {
    who,
    kind = who.startsWith('agent:') ? 'agent' : 'human',
    label,
    size = 18,
  }: { who: string; kind?: 'human' | 'agent' | 'session'; label?: string; size?: number } = $props();

  const initials = $derived(
    who
      .replace(/^[a-z]+:/, '')
      .split(/[\s._-]+/)
      .map((p) => p[0] ?? '')
      .join('')
      .slice(0, 2)
      .toUpperCase(),
  );
  const name = $derived(label ?? who);
</script>

<span class="avatar {kind}" style:--size="{size}px" title={name} role="img" aria-label={name}>
  {#if kind === 'human'}
    {initials}
  {:else if kind === 'agent'}
    <svg viewBox="0 0 16 16" aria-hidden="true"><rect x="3.5" y="5" width="9" height="7.5" rx="2" /><path d="M8 5V3M6.2 8.6h.01M9.8 8.6h.01" /></svg>
  {:else}
    <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M3 4.5h10v7H3zM5.5 7l1.5 1.2L5.5 9.4M8.5 9.5h2" /></svg>
  {/if}
</span>

<style>
  .avatar {
    flex: none;
    display: inline-grid;
    place-items: center;
    width: var(--size);
    height: var(--size);
    border-radius: 50%;
    background: var(--surface-active);
    color: var(--text-2);
    font-size: max(9px, calc(var(--size) * 0.48));
    font-weight: 600;
    letter-spacing: 0.01em;
    line-height: 1;
  }
  .agent,
  .session {
    border-radius: var(--radius-sm);
    background: var(--accent-soft);
    color: var(--accent-ink);
  }
  .session {
    background: var(--surface-active);
    color: var(--text-2);
  }
  svg {
    width: calc(var(--size) * 0.78);
    height: calc(var(--size) * 0.78);
    fill: none;
    stroke: currentColor;
    stroke-width: 1.5;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
</style>
