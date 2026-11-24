<script lang="ts">
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { clock } from '../../lib/clock.svelte';
  import { agoText, safeUrl } from '../../lib/format';
  import { link, runPath, decisionPath } from '../../lib/router.svelte';
  import type { ThreadEntry } from '../../lib/types';
  import Avatar from '../../lib/icons/Avatar.svelte';
  import Icon, { type IconName } from '../../lib/icons/Icon.svelte';
  import Composer from './Composer.svelte';

  /** One chronological thread: loom comments, the GitHub issue and PRs with their reviews, commits, CI, agents. */
  let {
    workId,
    entries,
    html,
    mirrorTo,
  }: { workId: string; entries: ThreadEntry[]; html: Record<string, string>; mirrorTo: string | null } = $props();

  type Filter = 'all' | 'comments' | 'github' | 'agents';
  let filter = $state<Filter>('all');
  /** An event's aside in plain words: Markdown table rows and headings left out (review N5: a plan's table). */
  const plainAside = (md: string) =>
    md
      .split('\n')
      .filter((l) => !l.trim().startsWith('|') && !l.trim().startsWith('#'))
      .join(' ')
      .replace(/[*_`]/g, '')
      .trim();
  const COMMENT_KINDS = new Set(['comment', 'issue_body', 'issue_comment', 'pr_body', 'pr_comment', 'review', 'review_comment']);
  const TEST: Record<Filter, (e: ThreadEntry) => boolean> = {
    all: () => true,
    comments: (e) => COMMENT_KINDS.has(e.kind),
    github: (e) => e.source === 'issue' || e.source === 'pr' || e.source === 'ci' || e.source === 'release',
    agents: (e) => e.source === 'agent' || e.actor_kind === 'agent',
  };
  const FILTERS: { key: Filter; label: string }[] = [
    { key: 'all', label: 'All' },
    { key: 'comments', label: 'Comments' },
    { key: 'github', label: 'GitHub' },
    { key: 'agents', label: 'Agents' },
  ];
  const shown = $derived(entries.filter(TEST[filter]));
  const counts = $derived(Object.fromEntries(FILTERS.map((f) => [f.key, entries.filter(TEST[f.key]).length])) as Record<Filter, number>);

  function icon(e: ThreadEntry): IconName {
    if (e.kind === 'commit') return 'commit';
    if (e.kind === 'pr_merged') return 'merged';
    if (e.kind === 'review' || e.kind === 'review_comment') return 'review';
    if (e.kind === 'deploy') return 'deploy';
    if (e.kind === 'tag') return 'tag';
    if (e.kind === 'decision_asked' || e.kind === 'decision_answered' || e.kind === 'gate_staged' || e.kind === 'gate_reviewed') return 'flag';
    if (e.kind === 'evidence') return 'shield';
    if (e.kind === 'blocked') return 'block';
    if (e.kind === 'created') return 'plus';
    if (e.kind === 'moved') return 'right';
    if (e.kind === 'issue_linked') return 'link';
    const by: Record<string, IconName> = { loom: 'comment', issue: 'issue', pr: 'pr', ci: 'ci', agent: 'agent', release: 'rocket' };
    return by[e.source] ?? 'comment';
  }
  const SOURCE: Record<string, string> = { loom: 'loom', issue: 'GitHub issue', pr: 'Pull request', ci: 'CI', agent: 'Agent', release: 'Release' };
  const tone = (e: ThreadEntry) =>
    e.state === 'changes_requested' || e.state === 'fail' || e.state === 'failure' || e.state === 'failed' || e.kind === 'run_lost' || e.kind === 'run_error' || e.kind === 'check_failed'
      ? 'bad'
      : e.state === 'approved' || e.state === 'ok' || e.state === 'success' || e.kind === 'pr_merged' || e.kind === 'release'
        ? 'good'
        : '';
  const actorKind = (e: ThreadEntry) => (e.actor_kind === 'agent' ? 'agent' : 'human');
  /** Agents and services are named by the entry itself ("builder started"), people by their login. */
  const who = (e: ThreadEntry) => (e.actor === 'service:gh' ? 'GitHub' : (e.actor ?? 'loom'));
  const named = (e: ThreadEntry) => e.actor_kind !== 'agent' && e.actor !== 'service:loom';
  const day = (ts: string) => new Date(ts).toLocaleDateString([], { weekday: 'short', day: 'numeric', month: 'short' });

  let editing = $state<string | null>(null);
  let draft = $state('');
  let confirming = $state<string | null>(null);
  let busy = $state(false);
  let body = $state('');

  async function post(text: string, mirror: boolean) {
    busy = true;
    const ok = await live.act(() => api.comment(workId, text, mirror), workId);
    busy = false;
    if (ok) {
      body = '';
      if (mirror) live.toast(`Posting to ${mirrorTo} in the background.`, 'info');
    }
  }
  async function save(id: string, text: string) {
    busy = true;
    if (await live.act(() => api.editComment(id, text), workId)) editing = null;
    busy = false;
  }
  async function remove(id: string) {
    confirming = null;
    await live.act(() => api.deleteComment(id), workId);
  }
  const mine = (e: ThreadEntry) => e.kind === 'comment' && !!e.comment_id && e.actor_kind === 'human';
</script>

<section class="thread" aria-label="Activity" data-thread={workId}>
  <header>
    <h2>Activity</h2>
    <div class="filters" role="group" aria-label="Show">
      {#each FILTERS as f (f.key)}
        <button class:on={filter === f.key} aria-pressed={filter === f.key} onclick={() => (filter = f.key)}
          >{f.label}<span class="n">{counts[f.key]}</span></button
        >
      {/each}
    </div>
  </header>

  <ol>
    {#each shown as e, i (e.id)}
      {#if i === 0 || day(shown[i - 1].at) !== day(e.at)}<li class="day" aria-hidden="true"><span>{day(e.at)}</span></li>{/if}
      {@const href = safeUrl(e.url)}
      {#if COMMENT_KINDS.has(e.kind) && e.body_md}
        <li class="entry boxed {e.source}" data-entry={e.id} data-kind={e.kind} data-comment={e.comment_id ?? undefined}>
          <div class="who">
            <Avatar who={who(e)} kind={actorKind(e)} size={20} />
            <span class="name">{who(e)}</span>
            <span class="what {tone(e)}">{e.title}</span>
            {#if e.path && !e.title.includes(e.path)}<code class="path" title={e.path}>{e.path}{e.line ? `:${e.line}` : ''}</code>{/if}
            <span class="grow"></span>
            <span class="src" title={SOURCE[e.source]}><Icon name={icon(e)} size={13} /><span class="srcw">{SOURCE[e.source]}</span></span>
            {#if href}
              <a class="when" {href} target="_blank" rel="noopener noreferrer" title="{e.at} · open on GitHub">{agoText(e.at, clock.now)}</a>
            {:else}
              <time class="when" datetime={e.at} title={e.at}>{agoText(e.at, clock.now)}</time>
            {/if}
            {#if e.edited_at}<span class="faint" title="edited {e.edited_at}">edited</span>{/if}
          </div>
          {#if editing === e.comment_id}
            <div class="edit">
              <Composer bind:value={draft} label="Edit comment" submitLabel="Save" {busy} autofocus onsubmit={(t) => save(e.comment_id!, t)} oncancel={() => (editing = null)} />
            </div>
          {:else}
            <!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitised by the server (pulldown-cmark + ammonia) -->
            <div class="md body">{@html html[e.id] ?? ''}</div>
          {/if}
          {#if e.mirror || mine(e)}
            <div class="foot">
              {#if e.mirror}
                {#if e.mirror.state === 'posted'}
                  <a class="mirror ok" href={safeUrl(e.mirror.url)} target="_blank" rel="noopener noreferrer"><Icon name="github" size={12} />Posted to {e.mirror.target}</a>
                {:else if e.mirror.state === 'pending'}
                  <span class="mirror"><Icon name="clock" size={12} />Posting to {e.mirror.target}…</span>
                {:else}
                  <span class="mirror bad" title={e.mirror.error ?? ''}><Icon name="x" size={12} />Couldn't post to {e.mirror.target}</span>
                {/if}
              {/if}
              <span class="grow"></span>
              {#if mine(e) && editing !== e.comment_id}
                {#if confirming === e.comment_id}
                  <span class="faint">Delete this comment?</span>
                  <button class="btn small danger" onclick={() => remove(e.comment_id!)}>Delete</button>
                  <button class="btn small ghost" onclick={() => (confirming = null)}>Keep</button>
                {:else}
                  <button class="btn ghost small icon" aria-label="Edit comment" title="Edit" onclick={() => ((editing = e.comment_id!), (draft = e.body_md ?? ''))}
                    ><Icon name="edit" size={13} /></button
                  >
                  <button class="btn ghost small icon" aria-label="Delete comment" title="Delete" onclick={() => (confirming = e.comment_id!)}
                    ><Icon name="trash" size={13} /></button
                  >
                {/if}
              {/if}
            </div>
          {/if}
        </li>
      {:else}
        <li class="entry line {e.source}" data-entry={e.id} data-kind={e.kind}>
          <span class="glyph {tone(e)}" title={SOURCE[e.source]}><Icon name={icon(e)} size={13} /></span>
          <span class="text">
            {#if named(e)}<span class="name">{who(e)}</span>{/if}
            {#if e.run_id}
              <a href={runPath(e.run_id)} onclick={link}>{e.title}</a>
            {:else if e.decision_id}
              <a href={decisionPath(e.decision_id)} onclick={link}>{e.title}</a>
            {:else}
              <span>{e.title}</span>
            {/if}
            {#if e.body_md}<span class="aside">{plainAside(e.body_md)}</span>{/if}
          </span>
          {#if href}
            <a class="when" {href} target="_blank" rel="noopener noreferrer" title={e.at}>{agoText(e.at, clock.now)}</a>
          {:else}
            <time class="when" datetime={e.at} title={e.at}>{agoText(e.at, clock.now)}</time>
          {/if}
        </li>
      {/if}
    {:else}
      <li class="none">{filter === 'all' ? 'No activity yet.' : `No ${FILTERS.find((f) => f.key === filter)?.label.toLowerCase()} yet.`}</li>
    {/each}
  </ol>

  <div class="compose">
    <Composer bind:value={body} {mirrorTo} {busy} onsubmit={post} />
  </div>
</section>

<style>
  .thread {
    display: grid;
    gap: var(--s3);
  }
  header {
    display: flex;
    align-items: center;
    gap: var(--s3);
    flex-wrap: wrap;
  }
  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
  }
  .filters {
    display: inline-flex;
    gap: 2px;
    margin-left: auto;
  }
  .filters button {
    all: unset;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 24px;
    padding: 0 8px;
    border-radius: var(--radius);
    color: var(--text-2);
    font-size: var(--text-sm);
    cursor: pointer;
    transition: background var(--fast) var(--ease);
  }
  .filters button:hover {
    background: var(--surface-hover);
  }
  .filters button.on {
    background: var(--surface-active);
    color: var(--text);
  }
  .filters button:focus-visible {
    outline: 2px solid var(--accent);
  }
  .n {
    color: var(--text-3);
    font-variant-numeric: tabular-nums;
  }
  ol {
    position: relative;
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 2px;
  }
  ol::before {
    content: '';
    position: absolute;
    left: 10px;
    top: 8px;
    bottom: 8px;
    width: 1px;
    background: var(--line);
  }
  .day {
    position: relative;
    margin: var(--s3) 0 var(--s1) 28px;
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-3);
  }
  .entry.line {
    position: relative;
    display: flex;
    align-items: flex-start;
    gap: var(--s2);
    min-height: 28px;
    padding: 5px 0;
    color: var(--text-2);
    font-size: var(--text-sm);
  }
  .glyph {
    position: relative;
    z-index: 1;
    display: inline-grid;
    place-items: center;
    flex: none;
    width: 21px;
    height: 21px;
    margin-top: -2px;
    border-radius: 50%;
    border: 1px solid var(--line);
    background: var(--surface-app);
    color: var(--text-3);
  }
  .glyph.good {
    color: var(--green);
  }
  .glyph.bad {
    color: var(--red);
  }
  .text {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .name {
    color: var(--text);
    font-weight: 500;
    margin-right: 4px;
  }
  .text a {
    color: inherit;
  }
  .aside {
    display: block;
    margin-top: 2px;
    color: var(--text-3);
    overflow: hidden;
    text-overflow: ellipsis;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
  }
  .when {
    flex: none;
    color: var(--text-3);
    font-size: var(--text-xs);
    white-space: nowrap;
  }
  a.when:hover {
    color: var(--text-2);
  }
  .entry.boxed {
    position: relative;
    z-index: 1;
    margin: var(--s2) 0;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    animation: enter var(--slow) var(--ease);
  }
  @keyframes enter {
    from {
      opacity: 0;
      transform: translateY(2px);
    }
  }
  .who {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 36px;
    padding: 0 var(--s3);
    font-size: var(--text-sm);
    min-width: 0;
  }
  .who .name {
    margin: 0;
  }
  .what {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-2);
  }
  .who > :global(*) {
    flex-shrink: 0;
  }
  .who > .what {
    flex-shrink: 1;
  }
  .what.good {
    color: var(--green-ink);
  }
  .what.bad {
    color: var(--amber-ink);
  }
  .path {
    padding: 0 4px;
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
    border: 1px solid var(--line);
    font-size: var(--text-xs);
    max-width: 320px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .grow {
    flex: 1;
  }
  .src {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .body {
    padding: 0 var(--s3) var(--s3) 40px;
  }
  .edit {
    padding: 0 var(--s3) var(--s3);
  }
  .foot {
    display: flex;
    align-items: center;
    gap: var(--s2);
    padding: 0 var(--s2) var(--s2) 40px;
    font-size: var(--text-xs);
  }
  .mirror {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    color: var(--text-3);
  }
  .mirror.ok {
    color: var(--text-2);
  }
  .mirror.bad {
    color: var(--red-ink);
  }
  .none {
    position: relative;
    padding: var(--s2) 0 var(--s2) 28px;
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  .compose {
    position: relative;
    z-index: 1;
    margin-top: var(--s2);
  }
  @media (max-width: 560px) {
    .srcw {
      display: none;
    }
  }
</style>
