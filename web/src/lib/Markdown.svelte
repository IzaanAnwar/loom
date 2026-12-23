<script lang="ts">
  import { copyText } from './copy';
  import { render } from './markdown';
  import { decisionPath, navigate, workPath } from './router.svelte';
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
  /** The preview ends inside a table: the link says how many rows the whole table has. */
  const rows = $derived.by(() => {
    if (!out?.preview || !/<\/table><\/div>$/.test(out.preview)) return 0;
    const tables = out.html.split('</table>');
    const at = out.preview.split('</table>').length - 2;
    return (tables[at]?.match(/<tr>/g)?.length ?? 1) - 1;
  });
  $effect(() => {
    if (html === null || !el) return;
    for (const t of el.querySelectorAll('table')) shape(t);
    onrender?.(el);
  });

  const IDS = /^\s*[A-Z][A-Z0-9]{0,9}-\d+(\s*,\s*[A-Z][A-Z0-9]{0,9}-\d+)*\s*$/;
  /** A table as the board reads one: only the column with the most words wraps (ids and short values stay on one
   *  line, and the table scrolls instead); a first column of single words is set as keys; a cell of item or
   *  decision ids links them; an empty "-" reads as a muted dash. */
  function shape(table: HTMLTableElement) {
    const words: number[] = [];
    const body = [...table.tBodies].flatMap((b) => [...b.rows]);
    for (const row of table.rows)
      [...row.cells].forEach((c, i) => (words[i] = (words[i] ?? 0) + (c.textContent ?? '').split(/\s+/).length));
    const wide = words.indexOf(Math.max(...words));
    const keys = body.length > 0 && body.every((r) => /^\S+$/.test(r.cells[0]?.textContent?.trim() ?? ''));
    for (const row of table.rows) {
      row.cells[wide]?.classList.add('prose');
      if (keys) row.cells[0]?.classList.add('key');
    }
    for (const cell of body.flatMap((r) => [...r.cells])) {
      const text = cell.textContent ?? '';
      if (text.trim() === '-') {
        cell.textContent = '—';
        cell.classList.add('none');
      } else if (!cell.children.length && IDS.test(text)) {
        cell.textContent = '';
        text.split(',').forEach((raw, i) => {
          const id = raw.trim();
          if (i) cell.append(', ');
          const a = document.createElement('a');
          a.href = /^D-\d+$/.test(id) ? decisionPath(id) : workPath(id);
          a.textContent = id;
          a.dataset.internal = '';
          cell.append(a);
        });
      }
    }
  }

  /** A link inside the board opens in the board. */
  function inApp(e: MouseEvent) {
    const a = (e.target as HTMLElement).closest<HTMLAnchorElement>('a[data-internal]');
    if (!a || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    navigate(a.getAttribute('href') ?? '/');
  }
</script>

<div class="mdbox">
  {#if html !== null}
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitised by the server (pulldown-cmark + ammonia) -->
    <div class="md" class:clamp={clamped && !open} class:faded={!!out?.preview && !open} bind:this={el} onclick={inApp}>{@html html}</div>
  {:else}
    <div class="md plain" class:clamp={!!cut}>{text}</div>
  {/if}
  {#if folds}
    <div class="ctl">
      <button class="link" onclick={() => (open = !open)} aria-expanded={open}>{open ? 'Show less' : rows ? `Show all ${rows} rows` : 'Show all'}</button>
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
  /* The preview's last lines fade, so a table cut after a row reads as continuing. */
  .faded {
    mask-image: linear-gradient(to bottom, #000 calc(100% - 24px), transparent);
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
