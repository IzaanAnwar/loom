<script lang="ts">
  import { copyText } from './copy';

  /** CER-574: long text (an email draft, a pasted log) folded to a few lines, with Show all and Copy; short text
   *  shows as it is, with neither. */
  let { text, lines = 4, label = 'text', copy = true }: { text: string; lines?: number; label?: string; copy?: boolean } =
    $props();
  let open = $state(false);
  let el = $state<HTMLElement | null>(null);
  let long = $state(false);
  $effect(() => {
    void text;
    if (el && !open) long = el.scrollHeight > el.clientHeight + 2;
  });
</script>

<div class="fold" class:open>
  <div class="text" bind:this={el} style:--lines={lines}>{text}</div>
  {#if long || open}
    <div class="ctl">
      <button class="link" onclick={() => (open = !open)} aria-expanded={open}>{open ? 'Show less' : 'Show all'}</button>
      {#if copy}<button class="link" onclick={() => copyText(text, label)}>Copy</button>{/if}
    </div>
  {/if}
</div>

<style>
  .fold {
    display: grid;
    gap: 2px;
    min-width: 0;
  }
  .text {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: var(--lines);
    line-clamp: var(--lines);
    overflow: hidden;
  }
  .open .text {
    display: block;
    -webkit-line-clamp: unset;
    line-clamp: unset;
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
