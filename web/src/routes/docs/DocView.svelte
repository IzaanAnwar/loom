<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { api } from '../../lib/api';
  import { clock } from '../../lib/clock.svelte';
  import { copyText } from '../../lib/copy';
  import { diagrams, highlight } from '../../lib/docs';
  import { agoText } from '../../lib/format';
  import Icon from '../../lib/icons/Icon.svelte';
  import { link } from '../../lib/router.svelte';
  import type { DocView } from '../../lib/types';
  import PageHeader from '../../shell/PageHeader.svelte';

  /** One document, rendered: markdown with its contents and front matter, code highlighted, a table for CSV, and
   *  images, PDF and HTML from the raw file (HTML sandboxed, no scripts). */
  let { path }: { path: string } = $props();

  let doc = $state<DocView | null>(null);
  let error = $state<string | null>(null);
  let body = $state<HTMLElement | null>(null);

  onMount(async () => {
    try {
      doc = await api.doc(path);
    } catch (e) {
      error = (e as Error).message;
      return;
    }
    await tick();
    if (!body) return;
    for (const a of body.querySelectorAll<HTMLAnchorElement>('a[href^="http"], a[href^="mailto:"]')) a.target = '_blank';
    await Promise.all([highlight(body), diagrams(body)]);
    body.dataset.rendered = '';
    if (location.hash) document.getElementById(decodeURIComponent(location.hash.slice(1)))?.scrollIntoView();
  });

  const size = (n: number) => (n < 1024 ? `${n} B` : n < 1024 * 1024 ? `${(n / 1024).toFixed(1)} KB` : `${(n / 1024 / 1024).toFixed(1)} MB`);
  const KIND: Record<string, string> = { markdown: 'Markdown', text: 'Text', code: 'Code', csv: 'CSV', tsv: 'TSV', image: 'Image', pdf: 'PDF', html: 'HTML' };
  const toc = $derived((doc?.toc ?? []).filter((h) => h.level > 1 || (doc?.toc ?? []).filter((t) => t.level === 1).length > 1));
  const head = $derived(doc?.rows?.[0] ?? []);
</script>

<main class="page" data-page="doc">
  <PageHeader title={doc?.name ?? path.split('/').pop() ?? 'Document'} icon="doc" sub={doc?.dir}>
    <a class="btn ghost small" href="/docs" onclick={link}>All docs</a>
    {#if doc}
      <button class="btn ghost small" type="button" onclick={() => copyText(doc!.path, 'the path')}>Copy path</button>
      <a class="btn ghost small" href={doc.raw} target="_blank" rel="noopener">Raw <Icon name="external" size={12} /></a>
    {/if}
  </PageHeader>

  {#if error}
    <div class="wrap"><p class="err" role="alert">Could not open {path}: {error}</p></div>
  {:else if !doc}
    <div class="wrap" aria-busy="true"><span class="skeleton"></span></div>
  {:else}
    <div class="wrap" class:has-toc={toc.length > 1}>
      <div class="main">
        <p class="meta faint">
          <span class="chip">{KIND[doc.kind] ?? doc.kind}</span>
          <span>{size(doc.size)}</span>
          {#if doc.modified}<span>·</span><span>changed {agoText(doc.modified, clock.now)}</span>{/if}
        </p>
        {#if doc.front_matter?.length}
          <dl class="front" aria-label="Front matter">
            {#each doc.front_matter as [k, v], i (i)}
              <dt>{k}</dt>
              <dd>{v}</dd>
            {/each}
          </dl>
        {/if}

        {#if doc.kind === 'markdown'}
          <!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitised by the server (pulldown-cmark + ammonia) -->
          <article class="md doc" bind:this={body}>{@html doc.html}</article>
        {:else if doc.kind === 'code'}
          <article class="doc" bind:this={body}><pre><code class="language-{doc.language}">{doc.text}</code></pre></article>
        {:else if doc.kind === 'text'}
          <article class="doc" bind:this={body}><pre class="text">{doc.text}</pre></article>
        {:else if doc.rows}
          <div class="table-wrap" bind:this={body}>
            <table class="grid">
              <thead><tr>{#each head as c, i (i)}<th>{c}</th>{/each}</tr></thead>
              <tbody>
                {#each doc.rows.slice(1) as r, i (i)}
                  <tr>{#each r as c, j (j)}<td>{c}</td>{/each}</tr>
                {/each}
              </tbody>
            </table>
          </div>
          {#if doc.truncated}<p class="faint">Showing the first {doc.rows.length} rows; open Raw for the rest.</p>{/if}
        {:else if doc.kind === 'image'}
          <figure class="image"><img src={doc.raw} alt={doc.name} /></figure>
        {:else if doc.kind === 'pdf'}
          <iframe class="frame" src={doc.raw} title={doc.name}></iframe>
        {:else if doc.kind === 'html'}
          <iframe class="frame" src={doc.raw} title={doc.name} sandbox="allow-same-origin" referrerpolicy="no-referrer"></iframe>
        {/if}
      </div>

      {#if toc.length > 1}
        <nav class="toc" aria-label="Contents">
          <p class="toc-title">Contents</p>
          {#each toc as h (h.id)}
            <a href="#{h.id}" style:padding-left="{(h.level - 1) * 10}px">{h.text}</a>
          {/each}
        </nav>
      {/if}
    </div>
  {/if}
</main>

<style>
  .wrap {
    padding: var(--s5);
  }
  .wrap.has-toc {
    display: grid;
    grid-template-columns: minmax(0, 860px) 220px;
    gap: var(--s8);
  }
  .main {
    min-width: 0;
    max-width: 860px;
  }
  .meta {
    display: flex;
    align-items: center;
    gap: var(--s2);
    margin: 0 0 var(--s4);
    font-size: var(--text-sm);
  }
  .front {
    display: grid;
    grid-template-columns: max-content minmax(0, 1fr);
    gap: 4px var(--s4);
    margin: 0 0 var(--s5);
    padding: var(--s3) var(--s4);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    font-size: var(--text-sm);
  }
  .front dt {
    color: var(--text-3);
    font-weight: 500;
  }
  .front dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .doc {
    font-size: 14px;
    line-height: 1.65;
  }
  .doc :global(h1),
  .doc :global(h2),
  .doc :global(h3),
  .doc :global(h4) {
    scroll-margin-top: 56px;
    line-height: 1.3;
  }
  .doc :global(h1) {
    font-size: var(--text-xl);
    margin: 28px 0 10px;
  }
  .doc :global(h2) {
    font-size: 17px;
    margin: 28px 0 8px;
    padding-bottom: 6px;
    border-bottom: 1px solid var(--line);
  }
  .doc :global(h3) {
    font-size: var(--text-lg);
    margin: 20px 0 6px;
  }
  .doc :global(p),
  .doc :global(ul),
  .doc :global(ol) {
    margin: 8px 0;
  }
  .doc :global(table) {
    display: block;
    max-width: 100%;
    overflow-x: auto;
    margin: 12px 0;
    font-size: var(--text-md);
  }
  .doc :global(th) {
    background: var(--surface-sunken);
    font-weight: 600;
    text-align: left;
  }
  .doc :global(img) {
    max-width: 100%;
    height: auto;
    border-radius: var(--radius-sm);
  }
  .doc :global(pre) {
    font-size: var(--text-sm);
    line-height: 1.55;
  }
  .doc :global(.diagram) {
    margin: 16px 0;
    padding: var(--s4);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    overflow-x: auto;
    text-align: center;
  }
  .doc :global(.diagram svg) {
    max-width: 100%;
    height: auto;
  }
  .doc :global(.diagram-error) {
    color: var(--red-ink);
    font-size: var(--text-sm);
  }
  .doc :global(.footnote-definition) {
    display: flex;
    gap: 6px;
    font-size: var(--text-sm);
    color: var(--text-2);
    scroll-margin-top: 56px;
  }
  .doc :global(.footnote-definition p) {
    margin: 0;
  }
  .doc :global(blockquote[class^='markdown-alert']) {
    padding: 8px 12px;
    border-left-width: 3px;
    border-radius: 0 var(--radius-sm) var(--radius-sm) 0;
    background: var(--surface);
    color: var(--text);
  }
  .doc :global(blockquote[class^='markdown-alert'])::before {
    display: block;
    margin-bottom: 2px;
    font-weight: 600;
  }
  .doc :global(.markdown-alert-note)::before {
    content: 'Note';
  }
  .doc :global(.markdown-alert-tip)::before {
    content: 'Tip';
  }
  .doc :global(.markdown-alert-important)::before {
    content: 'Important';
  }
  .doc :global(.markdown-alert-warning)::before {
    content: 'Warning';
  }
  .doc :global(.markdown-alert-caution)::before {
    content: 'Caution';
  }
  .doc :global(.markdown-alert-note),
  .doc :global(.markdown-alert-tip) {
    border-left-color: var(--accent);
  }
  .doc :global(.markdown-alert-warning),
  .doc :global(.markdown-alert-important) {
    border-left-color: var(--amber);
  }
  .doc :global(.markdown-alert-caution) {
    border-left-color: var(--red);
  }
  .text {
    margin: 0;
    padding: var(--s3) var(--s4);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    font: var(--text-sm) / 1.55 var(--mono);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  /* Syntax colours from the board's tokens, so both themes follow. */
  .doc :global(.hljs-keyword),
  .doc :global(.hljs-selector-tag),
  .doc :global(.hljs-built_in),
  .doc :global(.hljs-type) {
    color: var(--accent-ink);
  }
  .doc :global(.hljs-string),
  .doc :global(.hljs-regexp),
  .doc :global(.hljs-addition) {
    color: var(--green-ink);
  }
  .doc :global(.hljs-number),
  .doc :global(.hljs-literal),
  .doc :global(.hljs-attr),
  .doc :global(.hljs-attribute) {
    color: var(--amber-ink);
  }
  .doc :global(.hljs-title),
  .doc :global(.hljs-section),
  .doc :global(.hljs-name) {
    color: var(--violet);
  }
  .doc :global(.hljs-comment),
  .doc :global(.hljs-quote),
  .doc :global(.hljs-meta) {
    color: var(--text-3);
    font-style: italic;
  }
  .doc :global(.hljs-deletion) {
    color: var(--red-ink);
  }
  .table-wrap {
    max-height: calc(100dvh - 160px);
    overflow: auto;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .grid {
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  .grid th {
    position: sticky;
    top: 0;
    background: var(--surface-sunken);
    font-weight: 600;
    text-align: left;
  }
  .grid th,
  .grid td {
    padding: 4px 10px;
    border-bottom: 1px solid var(--line);
    border-right: 1px solid var(--line);
    white-space: nowrap;
    font-variant-numeric: tabular-nums;
  }
  .image {
    margin: 0;
  }
  .image img {
    max-width: 100%;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .frame {
    width: 100%;
    height: calc(100dvh - 150px);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--g0);
  }
  .toc {
    position: sticky;
    top: 60px;
    align-self: start;
    display: grid;
    gap: 2px;
    max-height: calc(100dvh - 80px);
    overflow: auto;
    font-size: var(--text-sm);
  }
  .toc-title {
    margin: 0 0 4px;
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .toc a {
    color: var(--text-2);
    padding-top: 2px;
    padding-bottom: 2px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .toc a:hover {
    color: var(--text);
  }
  .err {
    color: var(--red-ink);
  }
  @media (max-width: 1100px) {
    .wrap.has-toc {
      display: block;
    }
    .toc {
      display: none;
    }
  }
  @media (max-width: 600px) {
    .wrap {
      padding: var(--s4);
    }
  }
</style>
