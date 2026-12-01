<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon from '../lib/icons/Icon.svelte';

  /** A right-side panel over the page, shared by the laptop board's peek and the team hub's card panel. Clicking
   *  outside or the close button calls `onclose`; the caller handles Esc. */
  let {
    label,
    onclose,
    actions,
    hint,
    children,
    ...attrs
  }: {
    label: string;
    onclose: () => void;
    actions?: Snippet;
    hint?: Snippet;
    children: Snippet;
    [attr: `data-${string}`]: string | undefined;
  } = $props();
</script>

<div class="scrim" role="presentation" onclick={onclose}></div>
<aside class="peek" aria-label={label} {...attrs}>
  <div class="bar">
    {@render actions?.()}
    <span class="grow"></span>
    {#if hint}<span class="hint">{@render hint()}</span>{/if}
    <button class="btn ghost small icon" onclick={onclose} aria-label="Close" title="Close  Esc"><Icon name="close" size={14} /></button>
  </div>
  <div class="body">
    {@render children()}
  </div>
</aside>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 20;
    background: transparent;
  }
  .peek {
    position: fixed;
    top: 8px;
    right: 8px;
    bottom: 8px;
    z-index: 21;
    display: flex;
    flex-direction: column;
    width: clamp(440px, 46vw, 760px);
    max-width: calc(100vw - 16px);
    border-radius: var(--radius);
    /* An overlay tier: a step above the page in dark mode, ringed rather than shadowed there. */
    background: var(--surface-overlay);
    box-shadow: var(--shadow-overlay);
    overflow: hidden;
    animation: slide var(--slow) var(--ease);
  }
  @keyframes slide {
    from {
      opacity: 0;
      transform: translateX(16px);
    }
  }
  .bar {
    display: flex;
    align-items: center;
    gap: var(--s2);
    height: 40px;
    padding: 0 var(--s2) 0 var(--s3);
    border-bottom: 1px solid var(--line);
  }
  .grow {
    flex: 1;
  }
  .hint {
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .body {
    container-type: inline-size;
    flex: 1;
    overflow-y: auto;
  }
  @media (max-width: 960px) {
    .peek {
      width: calc(100vw - 16px);
      max-width: none;
    }
    .hint {
      display: none;
    }
  }
  @media (max-width: 720px) {
    .peek {
      inset: 0;
      width: 100vw;
      border-radius: 0;
    }
  }
</style>
