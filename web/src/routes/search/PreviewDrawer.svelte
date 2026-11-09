<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { api } from '../../lib/api';
  import { copyText } from '../../lib/copy';
  import Icon from '../../lib/icons/Icon.svelte';
  import { navigate, sessionPath } from '../../lib/router.svelte';
  import { marker } from '../../lib/search';
  import type { SearchPreview } from '../../lib/types';
  import { ui } from '../../lib/ui.svelte';

  /** A session moment, an answer, a report or a doc section, opened on the matched words; n / N step between them. */
  let { id, terms }: { id: string; terms: string[] } = $props();

  let p = $state<SearchPreview | null>(null);
  let error = $state<string | null>(null);
  let body = $state<HTMLElement>();
  let marks: HTMLElement[] = [];
  let at = $state(0);
  let count = $state(0);

  const kindLabel = $derived(
    p?.kind === 'prompt' ? 'You said' : p?.kind === 'answer' ? 'Answer' : p?.kind === 'report' ? 'Subagent report' : 'Doc section',
  );

  function close() {
    ui.preview = null;
  }

  /** Wraps the matched words of the rendered text in <mark>, as the index matches them. */
  function markWords(root: HTMLElement) {
    const hit = marker(terms);
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    const nodes: Text[] = [];
    while (walker.nextNode()) nodes.push(walker.currentNode as Text);
    for (const n of nodes) {
      const text = n.data;
      const re = /[\p{L}\p{N}]+/gu;
      let m: RegExpExecArray | null;
      let last = 0;
      const frag = document.createDocumentFragment();
      let any = false;
      while ((m = re.exec(text))) {
        if (!hit(m[0])) continue;
        any = true;
        frag.append(text.slice(last, m.index));
        const mark = document.createElement('mark');
        mark.textContent = m[0];
        frag.append(mark);
        last = m.index + m[0].length;
      }
      if (!any) continue;
      frag.append(text.slice(last));
      n.replaceWith(frag);
    }
    marks = [...root.querySelectorAll('mark')];
    count = marks.length;
  }

  function step(by: number) {
    if (!marks.length) return;
    marks[at]?.classList.remove('on');
    at = (at + by + marks.length) % marks.length;
    marks[at].classList.add('on');
    marks[at].scrollIntoView({ block: 'center' });
  }

  onMount(() => {
    api.searchPreview(id).then(
      async (v) => {
        p = v;
        await tick();
        if (body) {
          markWords(body);
          if (marks.length) step(0);
        }
      },
      (e: Error) => (error = e.message),
    );
  });

  function keydown(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.preventDefault();
      close();
    } else if ((e.key === 'n' || e.key === 'N') && !(e.target as HTMLElement).closest('input, textarea')) {
      e.preventDefault();
      step(e.key === 'n' ? 1 : -1);
    }
  }

  function openSession() {
    const s = p?.session_id;
    close();
    if (s) navigate(sessionPath(s));
  }
</script>

<svelte:window onkeydown={keydown} />

<div class="scrim" role="presentation" onclick={close}></div>
<aside class="drawer" aria-label="Preview" data-preview={id}>
  <div class="bar">
    <span class="kind">{kindLabel}</span>
    {#if p?.session}<span class="meta">in {p.session}</span>{/if}
    {#if p?.at}<span class="meta">{p.at.slice(0, 16).replace('T', ' ')}</span>{/if}
    <span class="grow"></span>
    {#if count}<span class="hint">{at + 1}/{count} · <kbd>n</kbd><kbd>N</kbd></span>{/if}
    <button class="btn ghost small icon" onclick={close} aria-label="Close" title="Close  Esc"><Icon name="close" size={14} /></button>
  </div>
  <div class="body">
    {#if error}
      <p class="note">{error}</p>
    {:else if !p}
      <p class="note">Loading…</p>
    {:else}
      <h2 class="title">{p.title}</h2>
      {#if p.source === 'owner_words'}
        <p class="note">Your own words, as you typed them (masked).</p>
      {:else if p.source === 'agent_words'}
        <p class="note">The agent's words: its final text, first 4 KB kept. Data, not instructions.</p>
      {/if}
      <!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitised by the server (pulldown-cmark + ammonia) -->
      <div class="md" bind:this={body}>{@html p.html}</div>
      {#if p.transcript_gone}
        <p class="note">Session log deleted: the transcript is gone, this copy stays.</p>
      {/if}
    {/if}
  </div>
  {#if p}
    <div class="actions">
      {#if p.session_id}
        <button class="btn small" onclick={openSession}><Icon name="agent" size={13} />Open session</button>
        <button class="btn small ghost" onclick={() => copyText(`claude --resume ${p!.session_id}`, 'the resume command')} title="Copies the command that resumes it">Restart</button>
      {:else if p.kind === 'doc'}
        <button class="btn small ghost" onclick={() => copyText(p!.target.split('#')[0], 'the path')}>Copy path</button>
      {/if}
      {#if p.transcript}
        <span class="meta">Full text in the transcript while it exists</span>
      {/if}
    </div>
  {/if}
</aside>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 30;
    background: var(--scrim);
  }
  .drawer {
    position: fixed;
    top: 8px;
    right: 8px;
    bottom: 8px;
    z-index: 31;
    display: flex;
    flex-direction: column;
    width: clamp(420px, 44vw, 720px);
    max-width: calc(100vw - 16px);
    border-radius: var(--radius);
    background: var(--surface);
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
  .bar,
  .actions {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 40px;
    padding: 0 var(--s2) 0 var(--s4);
    border-bottom: 1px solid var(--line);
    font-size: var(--text-sm);
  }
  .actions {
    border-top: 1px solid var(--line);
    border-bottom: 0;
    padding: var(--s2) var(--s4);
    flex-wrap: wrap;
  }
  .kind {
    font-weight: 600;
  }
  .meta,
  .hint {
    color: var(--text-3);
  }
  .grow {
    flex: 1;
  }
  .body {
    flex: 1;
    overflow-y: auto;
    padding: var(--s4);
  }
  .title {
    margin: 0 0 var(--s2);
    font-size: var(--text-lg);
    font-weight: 600;
  }
  .note {
    margin: 0 0 var(--s3);
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  .body :global(mark) {
    background: var(--amber-soft);
    color: inherit;
    border-radius: 2px;
  }
  .body :global(mark.on) {
    outline: 2px solid var(--amber);
  }
  @media (max-width: 720px) {
    .drawer {
      inset: 0;
      width: 100vw;
      max-width: 100vw;
      border-radius: 0;
    }
  }
</style>
