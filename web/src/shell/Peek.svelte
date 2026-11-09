<script lang="ts">
  import { link, navigate, workPath } from '../lib/router.svelte';
  import { ui } from '../lib/ui.svelte';
  import Icon from '../lib/icons/Icon.svelte';
  import ItemView from '../routes/work/ItemView.svelte';

  /** The item in a right-side panel over the page; Esc or the close button puts the page back. */
  let { id }: { id: string } = $props();

  function full(e: MouseEvent) {
    link(e);
    if (e.defaultPrevented) return;
    navigate(workPath(id));
  }
</script>

<div class="scrim" role="presentation" onclick={() => ui.closePeek()}></div>
<aside class="peek" aria-label="{id} details" data-peek={id}>
  <div class="bar">
    <a class="btn ghost small" href={workPath(id)} onclick={full} title="Open the full page"><Icon name="external" size={13} />Open</a>
    <span class="grow"></span>
    <span class="hint"><kbd>J</kbd><kbd>K</kbd> next · <kbd>Esc</kbd> close</span>
    <button class="btn ghost small icon" onclick={() => ui.closePeek()} aria-label="Close" title="Close  Esc"><Icon name="close" size={14} /></button>
  </div>
  <div class="body">
    {#key id}<ItemView {id} mode="peek" />{/key}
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
    background: var(--surface-app);
    box-shadow: var(--shadow-float);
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
