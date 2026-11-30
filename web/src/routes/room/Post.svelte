<script lang="ts">
  import { clock } from '../../lib/clock.svelte';
  import { ago } from '../../lib/format';
  import Markdown from '../../lib/Markdown.svelte';
  import { decisionPath, link, navigate, workPath } from '../../lib/router.svelte';
  import { STAGE_LABEL } from '../../lib/stages';
  import type { Message, RoomRef, Stage } from '../../lib/types';
  import { KIND_WORD, clockTime, hue, initials, isOwner, linkRefs, refsIn, sender } from './room';

  let {
    m,
    refs,
    head = true,
    replies = 0,
    repliers = [],
    lastReplyAt,
    open = false,
    hide,
    onthread,
    onreply,
    showTo = true,
    replyOf,
  }: {
    m: Message;
    refs: Record<string, RoomRef>;
    head?: boolean;
    replies?: number;
    repliers?: string[];
    lastReplyAt?: string;
    open?: boolean;
    /** Ids the channel already showed above: no link chip for them here. */
    hide?: Set<string>;
    onthread?: () => void;
    /** Reply to this message where it is (a desk thread reads as one conversation). */
    onreply?: () => void;
    /** Off in a desk thread, where who it is to goes without saying. */
    showTo?: boolean;
    /** The message this one answers, quoted above it where replies read inline (a desk thread). */
    replyOf?: Message;
  } = $props();

  /** A wall of agent text (CER-309) shows its first blocks with Show all. */
  const CUT = 480;
  const name = $derived('who' in m && m.who ? (m.who as string) : sender(m));
  const owner = $derived(isOwner(m));
  const images = $derived((m.files ?? []).filter((f) => f.mime.startsWith('image/')));
  const docs = $derived((m.files ?? []).filter((f) => !f.mime.startsWith('image/')));
  const fileUrl = (id: string) => `/api/artefacts/${encodeURIComponent(id)}/file`;
  const size = (b: number) => (b < 1024 ? `${b} B` : b < 1024 * 1024 ? `${Math.round(b / 1024)} KB` : `${(b / 1048576).toFixed(1)} MB`);
  const chips = $derived(refsIn(m.text, refs).filter((r) => !hide?.has(r.id)).slice(0, 4));
  const word = $derived(KIND_WORD[m.kind]);

  function href(r: RoomRef): string {
    if (r.kind === 'work') return workPath(r.id);
    if (r.kind === 'decision') return decisionPath(r.id);
    if (r.kind === 'artefact') return `/api/artefacts/${encodeURIComponent(r.id)}/file`;
    return r.id;
  }
  const external = (r: RoomRef) => r.kind === 'pr' || r.kind === 'artefact';
  const stateLabel = (r: RoomRef) => (r.kind === 'work' && r.state ? (STAGE_LABEL[r.state as Stage] ?? r.state) : (r.state ?? ''));
  const short = (r: RoomRef) => (r.kind === 'pr' ? (r.title.split(' ')[0].split('/').pop() ?? r.id) : r.id);
  const linked = (el: HTMLElement) => linkRefs(el, refs, (r) => ({ href: href(r), label: short(r), external: external(r) }));
  /** An id linked inside the text opens in the board, as the chips below it do. */
  function inApp(e: MouseEvent) {
    const a = (e.target as HTMLElement).closest<HTMLAnchorElement>('a[data-internal]');
    if (!a || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    navigate(a.getAttribute('href') ?? '/');
  }
  const quote = (t: string) => {
    const line = t.split('\n').find((l) => l.trim()) ?? '';
    return line.length > 90 ? `${line.slice(0, 89)}…` : line;
  };
</script>

<article class="post" class:cont={!head} class:mine={owner} class:open data-post={m.id} data-msg={m.id} tabindex="-1">
  <div class="gutter" aria-hidden="true">
    {#if head}
      <span class="av" class:you={owner} class:sub={!owner && name.includes('/')} style:--h={hue(name)}>{owner ? 'You' : initials(name)}</span>
    {:else}
      <time class="hover-time" datetime={m.at}>{clockTime(m.at)}</time>
    {/if}
  </div>
  <div class="body">
  {#if head}
    <header>
      <strong class="from" title={sender(m)}>{name}</strong>
      {#if owner && m.via === 'board'}<span class="via" title="Written on the board: the session reads it as the owner's">owner</span>{/if}
      {#if word}<span class="kind {m.kind}">{word}</span>{/if}
      {#if showTo && m.to !== 'all'}<span class="to">to {m.to === 'owner' ? 'you' : m.to}</span>{/if}
      <time datetime={m.at} title="{new Date(m.at).toLocaleString()} · {ago(m.at, clock.now)}">{clockTime(m.at)}</time>
    </header>
  {/if}
  {#if replyOf}
    <p class="quote" data-reply-of={replyOf.id}><span class="qn">{sender(replyOf)}</span> {quote(replyOf.text)}</p>
  {/if}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="text" onclick={inApp}><Markdown text={m.text} cut={CUT} onrender={linked} /></div>
  {#if images.length}
    <p class="shots" aria-label="Images">
      {#each images as f (f.id)}
        <a href={fileUrl(f.id)} target="_blank" rel="noopener" title="{f.name} · {size(f.bytes)}" data-file={f.id}><img src={fileUrl(f.id)} alt={f.name} loading="lazy" /></a>
      {/each}
    </p>
  {/if}
  {#if docs.length}
    <p class="chips" aria-label="Files">
      {#each docs as f (f.id)}
        <a class="chip" href={fileUrl(f.id)} target="_blank" rel="noopener" title={f.name} data-file={f.id}><span class="cid">{f.name}</span><span class="cstate">{size(f.bytes)}</span></a>
      {/each}
    </p>
  {/if}
  {#if chips.length}
    <p class="chips" aria-label="Linked">
      {#each chips as r (r.id)}
        <a class="chip" href={href(r)} onclick={external(r) ? undefined : link} target={external(r) ? '_blank' : undefined} rel={external(r) ? 'noopener' : undefined} title={r.title}>
          {#if r.image}<img src={r.image} alt="" loading="lazy" width="20" height="14" />{/if}
          <span class="cid">{short(r)}</span>{#if stateLabel(r)}<span class="cstate">{stateLabel(r)}</span>{/if}
        </a>
      {/each}
    </p>
  {/if}
  {#if onthread && (replies || open)}
    <button class="thread" onclick={onthread}>
      {#if replies}
        <strong>{replies} {replies === 1 ? 'reply' : 'replies'}</strong>
        <span>{repliers.slice(0, 3).join(', ')}{lastReplyAt ? ` · last ${ago(lastReplyAt, clock.now)}` : ''}</span>
      {:else}
        <strong>Reply</strong><span>no reply yet</span>
      {/if}
    </button>
  {/if}
  {#if onreply}<button class="act" onclick={onreply} aria-label="Reply to {m.id}">Reply</button>{/if}
  </div>
</article>

<style>
  .post {
    position: relative;
    display: grid;
    grid-template-columns: 36px minmax(0, 1fr);
    column-gap: var(--s2);
    padding: var(--s2) var(--s4) 2px;
    min-width: 0;
    outline: none;
  }
  .body {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 2px;
    min-width: 0;
  }
  .gutter {
    display: flex;
    justify-content: center;
    padding-top: 2px;
  }
  .av {
    display: inline-grid;
    place-items: center;
    width: 30px;
    height: 30px;
    border-radius: 7px;
    background: hsl(var(--h) 45% 88%);
    color: hsl(var(--h) 45% 26%);
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.02em;
  }
  .av.sub {
    width: 24px;
    height: 24px;
    margin-top: 3px;
    border-radius: 50%;
    font-size: 9.5px;
  }
  .av.you {
    background: var(--accent);
    color: var(--on-accent);
    font-size: 10px;
  }
  :global(:root[data-theme='dark']) .av:not(.you) {
    background: hsl(var(--h) 30% 26%);
    color: hsl(var(--h) 55% 84%);
  }
  @media (prefers-color-scheme: dark) {
    :global(:root:not([data-theme='light'])) .av:not(.you) {
      background: hsl(var(--h) 30% 26%);
      color: hsl(var(--h) 55% 84%);
    }
  }
  .hover-time {
    visibility: hidden;
    color: var(--text-3);
    font-size: 10px;
    line-height: 22px;
    font-variant-numeric: tabular-nums;
  }
  .post:hover .hover-time {
    visibility: visible;
  }
  .via {
    padding: 0 5px;
    border-radius: var(--radius-pill);
    background: var(--accent-soft);
    color: var(--accent-ink);
    font-size: var(--text-xs);
    line-height: 17px;
  }
  .act {
    position: absolute;
    top: 4px;
    right: var(--s4);
    padding: 1px 8px;
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    background: var(--surface-raised);
    color: var(--text-2);
    font: inherit;
    font-size: var(--text-xs);
    opacity: 0;
    cursor: pointer;
  }
  .post:hover .act,
  .act:focus-visible {
    opacity: 1;
  }
  @media (hover: none) {
    .act {
      position: static;
      justify-self: start;
      opacity: 1;
    }
  }
  .shots {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    margin: 4px 0;
  }
  .shots img {
    display: block;
    max-width: min(320px, 100%);
    max-height: 220px;
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    object-fit: contain;
    background: var(--surface-sunken);
  }
  .post.cont {
    padding-top: 0;
  }
  .post.cont .gutter {
    padding-top: 0;
  }
  .post:hover,
  .post:focus-visible {
    background: var(--surface-hover);
  }
  .post:focus-visible {
    box-shadow: inset 2px 0 0 var(--accent);
  }
  header {
    display: flex;
    align-items: baseline;
    gap: var(--s2);
    min-width: 0;
    flex-wrap: wrap;
  }
  .from {
    font-size: var(--text-sm);
  }
  .mine .from {
    color: var(--accent-ink);
  }
  .kind {
    padding: 0 6px;
    border-radius: var(--radius-pill);
    background: var(--surface-sunken);
    color: var(--text-2);
    font-size: var(--text-xs);
    line-height: 18px;
  }
  .kind.request {
    background: var(--amber-soft);
    color: var(--amber-ink);
  }
  .kind.handoff {
    background: var(--accent-soft);
    color: var(--accent-ink);
  }
  .to,
  time {
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .text {
    margin: 0;
    font-size: var(--text-sm);
    line-height: 1.5;
    overflow-wrap: anywhere;
    min-width: 0;
  }
  .text :global(p) {
    margin: 0;
  }
  .text :global(p + *),
  .text :global(* + p) {
    margin-top: 4px;
  }
  .text :global(.ref) {
    font-family: var(--mono);
    font-size: 0.95em;
  }
  .quote {
    margin: 0 0 2px;
    padding-left: var(--s2);
    border-left: 2px solid var(--line-strong);
    color: var(--text-2);
    font-size: var(--text-xs);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .qn {
    font-weight: 600;
  }
  .thread {
    justify-self: start;
    border: 0;
    background: none;
    padding: 2px 0;
    color: var(--accent-ink);
    font: inherit;
    font-size: var(--text-xs);
    cursor: pointer;
  }
  .thread {
    display: inline-flex;
    gap: var(--s2);
    align-items: baseline;
    flex-wrap: wrap;
  }
  .thread span {
    color: var(--text-3);
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 4px var(--s2);
    margin: 2px 0;
    min-width: 0;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    max-width: 100%;
    padding: 0 var(--s2);
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    color: var(--text-2);
    font-size: var(--text-xs);
    line-height: 22px;
    text-decoration: none;
  }
  .chip:hover {
    background: var(--surface-hover);
    color: var(--text);
  }
  .chip img {
    flex: none;
    object-fit: cover;
    border-radius: 2px;
  }
  .cid {
    font-family: var(--mono);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .cstate {
    flex: none;
    color: var(--text-3);
  }
</style>
