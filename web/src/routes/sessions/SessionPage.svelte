<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import { clock } from '../../lib/clock.svelte';
  import { ago, clockTime, prName } from '../../lib/format';
  import { live } from '../../lib/live.svelte';
  import { link, route, runPath } from '../../lib/router.svelte';
  import ChatMoment from './ChatMoment.svelte';
  import { throttle } from '../../lib/throttle';
  import { ui } from '../../lib/ui.svelte';
  import type { Message, SessionView } from '../../lib/types';
  import PageHeader from '../../shell/PageHeader.svelte';
  import Avatar from '../../lib/icons/Avatar.svelte';
  import Icon from '../../lib/icons/Icon.svelte';
  import StatusIcon from '../../lib/icons/StatusIcon.svelte';
  import { repoName } from '../home/words';

  /** One session: what it owns (areas, items, PRs, branches), its agents, and its message thread, where the
   *  owner can write to it. It reads the owner's message on its next turn. */
  let { id }: { id: string } = $props();
  /** LOOM-655: a search hit opens the session at its transcript line. */
  const at = $derived(Number(new URLSearchParams(route.search).get('at')) || 0);

  let view = $state<SessionView | null>(null);
  let error = $state<string | null>(null);
  let text = $state('');
  let sending = $state(false);

  async function load() {
    try {
      view = await api.session(id);
      error = null;
    } catch (e) {
      error = (e as Error).message;
    }
  }
  onMount(() => {
    void live.start();
    void load();
  });
  const later = throttle(() => void load(), 500);
  $effect(() => {
    const e = live.lastEvent;
    if (!e) return;
    if (e.session_id === id || e.to_session === id || e.type.startsWith('msg.') || e.type.startsWith('area.')) later();
  });

  const name = $derived(view?.session.name ?? `session ${id.slice(0, 8)}`);
  const status = $derived(view?.lane?.status ?? (view?.session.ended_at ? 'ended' : 'gone'));
  const agents = $derived((view?.lane?.runs ?? []).filter((r) => r.kind !== 'session'));

  function who(m: Message): string {
    if (m.direction === 'out') return m.from_name ?? name;
    if (!m.from_actor.includes(':')) return `${m.from_actor} (owner)`;
    return m.from_name ?? (m.from_session ? `session ${m.from_session.slice(0, 8)}` : m.from_actor);
  }

  async function send() {
    const t = text.trim();
    if (!t) return;
    sending = true;
    const ok = await live.act(() => api.message(id, t));
    sending = false;
    if (ok) {
      text = '';
      live.toast(`Sent to ${name}; it reads it on its next turn`, 'info');
      await load();
    }
  }

  async function releaseArea(repo: string, glob?: string) {
    if (await live.act(() => api.releaseArea(repo, glob))) await load();
  }
</script>

<main class="page" data-page="session">
  <PageHeader title={name} icon="agent" sub={view ? `${status}${view.session.is_orchestrator ? ' · orchestrator' : ''}` : undefined}>
    <a class="btn ghost small" href="/team" onclick={link}><Icon name="team" size={13} />Team</a>
  </PageHeader>

  {#if at}<ChatMoment session={id} {at} />{/if}
  {#if error}
    <p class="err" role="alert">{error}</p>
  {:else if view}
    <div class="grid">
      <section class="thread" aria-label="Messages">
        <h2 class="section-title">Messages</h2>
        <ol class="msgs">
          {#each view.messages as m (m.id + m.direction)}
            <li class="msg {m.direction}" class:owner={!m.from_actor.includes(':')}>
              <div class="head">
                <Avatar who={m.from_actor.includes(':') ? who(m) : m.from_actor} kind={m.from_actor.includes(':') ? 'session' : undefined} size={18} />
                <strong>{who(m)}</strong>
                <span class="to">to {m.direction === 'out' ? m.to : m.to === id ? 'this session' : m.to}</span>
                <span class="grow"></span>
                <span class="when" title={m.at}>{ago(m.at, clock.now)}</span>
                {#if m.direction === 'in'}
                  <span class="read" title={m.acked_at ? `Read ${m.acked_at}` : 'Not read yet'}>{m.acked_at ? 'read' : 'unread'}</span>
                {/if}
              </div>
              <p class="text">{m.text}</p>
            </li>
          {:else}
            <li class="empty">No messages this week. Sessions write with <code>loom msg --to "{name}" "…"</code>.</li>
          {/each}
        </ol>
        <form class="compose" onsubmit={(e) => (e.preventDefault(), void send())}>
          <label class="sr-only" for="msg-{id}">Message {name}</label>
          <textarea
            id="msg-{id}"
            class="input"
            rows="3"
            placeholder="Message {name}. It reads it on its next turn."
            bind:value={text}
            onkeydown={(e) => {
              if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
                e.preventDefault();
                void send();
              }
            }}
          ></textarea>
          <div class="row-end">
            <button class="btn primary small" type="submit" disabled={sending || !text.trim()} title="⌘ Enter">Send</button>
          </div>
        </form>
      </section>

      <aside class="side" aria-label="What it owns">
        <div class="part">
          <h3>Where</h3>
          <p class="where">{view.repos.map(repoName).join(' · ') || 'no repo yet'}</p>
          {#if view.session.cwd}<p class="cwd mono">{view.session.cwd}</p>{/if}
          <p class="meta">started {ago(view.session.started_at, clock.now)} ago · seen {ago(view.session.last_seen_at, clock.now)} ago</p>
        </div>
        <div class="part">
          <h3>Areas</h3>
          {#each view.areas as a (a.repo + (a.glob ?? ''))}
            <div class="area">
              <Icon name="shield" size={13} />
              <span class="t">{repoName(a.repo)}{#if a.glob}<span class="glob mono">{a.glob}</span>{/if}</span>
              {#if !a.live}<span class="chip warning" title="Its session went quiet; the claim lapses then">quiet · lapses {clockTime(a.lapses_at).slice(0, 5)}</span>{/if}
              <button class="btn ghost small" onclick={() => releaseArea(a.repo, a.glob)} title="Release the claim">Release</button>
            </div>
          {:else}
            <p class="empty">No area claimed. A session claims one with <code>loom session claim repo:NAME</code>.</p>
          {/each}
        </div>
        <div class="part">
          <h3>Owns</h3>
          {#each view.claims as c (c.kind + c.target)}
            {#if c.kind === 'work'}
              {@const card = live.cards().find((k) => k.id === c.target)}
              <button class="row" onclick={() => ui.openPeek(c.target)}><Icon name="board" size={13} /><span class="t">{c.target}{card ? ` ${card.title}` : ''}</span><span class="when">{c.how}</span></button>
            {:else}
              <div class="row static"><Icon name={c.kind === 'pr' ? 'pr' : 'branch'} size={13} /><span class="t">{c.kind === 'pr' ? prName(c.target) : c.target}</span><span class="when">{c.how}</span></div>
            {/if}
          {:else}
            <p class="empty">No item, PR or branch claimed.</p>
          {/each}
        </div>
        <div class="part">
          <h3>Agents</h3>
          {#each agents as r (r.id)}
            <a class="row" href={runPath(r.id)} onclick={link}>
              <StatusIcon state={r.exec_state} /><span class="kind">{r.kind}</span>
              <span class="t">{r.work ? `${r.work.id} ${r.work.title}` : 'no item'}</span>
              <span class="when">{ago(r.last_seen_at, clock.now)}</span>
            </a>
          {:else}
            <p class="empty">No subagents running.</p>
          {/each}
        </div>
      </aside>
    </div>
  {:else}
    <div class="grid" aria-busy="true"><span class="skeleton"></span></div>
  {/if}
</main>

<style>
  .page {
    display: flex;
    flex-direction: column;
    min-height: 100%;
  }
  .err {
    margin: var(--s4) var(--s6);
    color: var(--red-ink);
  }
  .grid {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 320px;
    gap: var(--s6);
    padding: var(--s4) var(--s6) var(--s8);
    max-width: 1180px;
  }
  .thread {
    display: grid;
    align-content: start;
    gap: var(--s3);
    min-width: 0;
  }
  .msgs {
    display: grid;
    gap: var(--s2);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .msg {
    display: grid;
    gap: 4px;
    padding: var(--s2) var(--s3);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .msg.out {
    background: var(--surface-sunken);
  }
  .head {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-width: 0;
    font-size: var(--text-sm);
  }
  .to,
  .when,
  .read {
    color: var(--text-3);
    font-size: var(--text-xs);
    white-space: nowrap;
  }
  .grow {
    flex: 1;
  }
  .text {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .compose {
    display: grid;
    gap: var(--s2);
  }
  .compose textarea {
    resize: vertical;
  }
  .row-end {
    display: flex;
    justify-content: flex-end;
  }
  .side {
    display: grid;
    align-content: start;
    gap: var(--s4);
    min-width: 0;
  }
  .part {
    display: grid;
    gap: 2px;
  }
  h3 {
    margin: 0 0 2px;
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-3);
  }
  .where {
    margin: 0;
  }
  .cwd,
  .meta {
    margin: 0;
    color: var(--text-3);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }
  .area,
  .row {
    all: unset;
    box-sizing: border-box;
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 30px;
    padding: 0 6px;
    border-radius: var(--radius);
    color: var(--text);
    min-width: 0;
  }
  .row:not(.static) {
    cursor: pointer;
  }
  .row:not(.static):hover {
    background: var(--surface-hover);
    text-decoration: none;
  }
  .row:focus-visible {
    outline: 2px solid var(--accent);
  }
  .area :global(.icon),
  .row :global(.icon) {
    flex: none;
    color: var(--text-3);
  }
  .t {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .glob {
    margin-left: 6px;
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .kind {
    flex: none;
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  .empty {
    margin: 0;
    padding: 2px 6px;
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  code {
    font-family: var(--mono);
    font-size: var(--text-xs);
  }
  @media (max-width: 960px) {
    .grid {
      grid-template-columns: 1fr;
      padding: var(--s3) var(--s4) var(--s6);
    }
  }
</style>
