<script lang="ts">
  import { copyText } from './copy';
  import { render } from './markdown';
  import type { RenderedText } from './types';

  /** An ask or a message as rendered Markdown. With `cut`, a long text shows its start (whole blocks, whole table
   *  rows) with Show all; one long block that can't be cut shows its first lines. `copy` names it for a Copy of the
   *  raw text there. Until the render arrives the text shows as written. `onrender` gets the rendered element each
   *  time it changes. */
  let {
    text,
    cut,
    copy,
    onrender,
  }: { text: string; cut?: number; copy?: string; onrender?: (el: HTMLElement) => void } = $props();

  let out = $state<RenderedText | null>(null);
  let open = $state(false);
  let el = $state<HTMLElement | null>(null);

  $effect(() => {
    const want = text;
    const n = cut;
    out = null;
    render(want, n).then(
      (r) => {
        if (want === text && n === cut) out = r;
      },
      () => undefined,
    );
  });
  const html = $derived(out ? (open || !out.preview ? out.html : out.preview) : null);
  const clamped = $derived(!!out && !out.preview && !!cut && text.length > cut);
  const folds = $derived(!!out?.preview || clamped);
  $effect(() => {
    if (html !== null && el) onrender?.(el);
  });
</script>

<div class="mdbox">
  {#if html !== null}
    <!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitised by the server (pulldown-cmark + ammonia) -->
    <div class="md" class:clamp={clamped && !open} bind:this={el}>{@html html}</div>
  {:else}
    <div class="md plain" class:clamp={!!cut}>{text}</div>
  {/if}
  {#if folds}
    <div class="ctl">
      <button class="link" onclick={() => (open = !open)} aria-expanded={open}>{open ? 'Show less' : 'Show all'}</button>
      {#if copy}<button class="link" onclick={() => copyText(text, copy)}>Copy</button>{/if}
    </div>
  {/if}
</div>

<style>
  .mdbox {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 4px;
    min-width: 0;
  }
  .md {
    font-size: inherit;
    line-height: inherit;
    min-width: 0;
  }
  .plain {
    white-space: pre-wrap;
  }
  .clamp {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 6;
    line-clamp: 6;
    overflow: hidden;
  }
  .ctl {
    display: flex;
    gap: var(--s3);
  }
  .link {
    all: unset;
    cursor: pointer;
    font-size: var(--text-xs);
    color: var(--accent-ink);
  }
  .link:hover {
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  .link:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
    border-radius: 2px;
  }
</style>
