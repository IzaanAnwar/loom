<script lang="ts">
  import type { Channel, DeskThread, SessionCard } from '../../lib/types';
  import { link } from '../../lib/router.svelte';
  import { STAGE_LABEL } from '../../lib/stages';
  import Icon from '../../lib/icons/Icon.svelte';
  import { channelPath, deskPath, hue, initials, type View } from './room';

  /** The rail (CER-316): the owner's places first (Overview, Needs you), then the desk (everyone and each session),
   *  then items, and the agents' own channels folded under Agents. Unread is bold with a count; a question waiting
   *  on the owner is a red badge. */
  let {
    channels,
    desk,
    needs,
    view,
    active,
    onpick,
  }: {
    channels: Channel[] | null;
    desk: DeskThread[] | null;
    needs: number | null;
    view: View;
    /** Each session's status from its card, so a desk dot reads as the presence pane does. */
    active: Map<string, SessionCard['status']>;
    onpick?: () => void;
  } = $props();

  const AGENTS = 'loom.room.agents';
  const GONE = 'loom.room.gone';
  let agentsOpen = $state(read(AGENTS));
  let goneOpen = $state(read(GONE));
  function read(key: string): boolean {
    try {
      return localStorage.getItem(key) === 'open';
    } catch {
      return false;
    }
  }
  function remember(key: string, open: boolean) {
    try {
      localStorage.setItem(key, open ? 'open' : 'closed');
    } catch {
      // private window: the rail still works, it just forgets
    }
  }
  function toggle() {
    agentsOpen = !agentsOpen;
    remember(AGENTS, agentsOpen);
  }
  function toggleGone() {
    goneOpen = !goneOpen;
    remember(GONE, goneOpen);
  }

  /** Sessions gone by `room who`'s rule (ended, or quiet a day) fold under Gone, as `room who` counts them. */
  const here = $derived((desk ?? []).filter((t) => !t.gone));
  const gone = $derived((desk ?? []).filter((t) => t.gone));
  const goneUnread = $derived(gone.reduce((n, t) => n + t.unread, 0));

  const items = $derived((channels ?? []).filter((c) => c.kind === 'item'));
  const agents = $derived((channels ?? []).filter((c) => c.kind === 'all' || c.kind === 'repo'));
  const agentsUnread = $derived(agents.reduce((n, c) => n + c.unread, 0));
  const on = (id: string) =>
    (view.kind === 'overview' && id === 'overview') ||
    (view.kind === 'needs' && id === 'owner') ||
    (view.kind === 'desk' && id === `desk:${view.id}`) ||
    (view.kind === 'channel' && id === view.id);
  const pick = (e: MouseEvent) => (link(e), onpick?.());
</script>

{#snippet badge(unread: number, open: number, mentions = 0)}
  {#if open}<span class="mention" aria-label="{open} {open === 1 ? 'question' : 'questions'} for you">{open}</span>{/if}
  {#if mentions}<span class="at" aria-label="{mentions} unread {mentions === 1 ? 'message names' : 'messages name'} you">@{mentions}</span>{/if}
  {#if unread}<span class="count" aria-label="{unread} unread">{unread}</span>{/if}
{/snippet}

{#snippet deskRow(t: DeskThread)}
  <li>
    <a
      class="ch desk"
      class:on={on(t.id)}
      class:unread={t.unread > 0}
      class:gone={t.gone}
      href={deskPath(t.desk)}
      onclick={pick}
      data-channel={t.id}
      aria-current={on(t.id) ? 'page' : undefined}
      title="{t.label} · {t.live ? (active.get(t.desk) ?? 'quiet') : 'not running'}{t.last ? `: ${t.last}` : ''}"
    >
      {#if t.desk === 'all'}
        <span class="glyph" aria-hidden="true"><Icon name="team" size={14} /></span>
      {:else}
        <span class="chip" style:--h={hue(t.label)} aria-hidden="true">{initials(t.label)}<span class="dot {active.get(t.desk) ?? 'quiet'}"></span></span>
      {/if}
      <span class="label">{t.label}</span>
      {@render badge(t.unread, t.open)}
    </a>
  </li>
{/snippet}

<nav class="channels" aria-label="Channels">
  <ul class="list">
    <li>
      <a class="ch" class:on={on('overview')} href="/room" onclick={pick} data-channel="overview" aria-current={on('overview') ? 'page' : undefined}>
        <span class="glyph" aria-hidden="true"><Icon name="home" size={14} /></span><span class="label">Overview</span>
      </a>
    </li>
    <li>
      <a class="ch" class:on={on('owner')} class:unread={!!needs} href={channelPath('owner')} onclick={pick} data-channel="owner" aria-current={on('owner') ? 'page' : undefined}>
        <span class="glyph" aria-hidden="true"><Icon name="inbox" size={14} /></span><span class="label">Needs you</span>
        {#if needs}<span class="mention" aria-label="{needs} waiting on you">{needs}</span>{/if}
      </a>
    </li>
  </ul>

  <h3>Desk</h3>
  {#if !desk}
    <ul class="list" aria-hidden="true">{#each [0, 1, 2] as i (i)}<li><span class="skel"></span></li>{/each}</ul>
  {:else}
    <ul class="list" aria-label="Desk">
      {#each here as t (t.id)}{@render deskRow(t)}{/each}
    </ul>
    {#if gone.length}
      <button class="fold gone-fold" onclick={toggleGone} aria-expanded={goneOpen} aria-controls="rail-gone" data-desk-gone={gone.length}>
        <span class="caret" class:open={goneOpen} aria-hidden="true"><Icon name="right" size={11} /></span>
        Gone {gone.length}
        {#if !goneOpen && goneUnread}<span class="count" aria-label="{goneUnread} unread">{goneUnread}</span>{/if}
      </button>
      {#if goneOpen}<ul class="list" id="rail-gone" aria-label="Gone sessions">{#each gone as t (t.id)}{@render deskRow(t)}{/each}</ul>{/if}
    {/if}
  {/if}

  <h3>Items</h3>
  {#if !channels}
    <ul class="list" aria-hidden="true">{#each [0, 1, 2] as i (i)}<li><span class="skel"></span></li>{/each}</ul>
  {:else}
    <ul class="list">
      {#each items as c (c.id)}
        <li>
          <a class="ch item" class:on={on(c.id)} class:unread={c.unread > 0} href={channelPath(c.id)} onclick={pick} data-channel={c.id} aria-current={on(c.id) ? 'page' : undefined} title="{c.id} {c.label}{c.stage ? ` · ${STAGE_LABEL[c.stage]}` : ''}">
            <span class="id">{c.id}</span><span class="label">{c.label}</span>
            {@render badge(c.unread, c.open, c.mentions)}
          </a>
        </li>
      {:else}
        <li class="none">An item gets a channel when someone writes about it.</li>
      {/each}
    </ul>
  {/if}

  <h3>
    <button class="fold" onclick={toggle} aria-expanded={agentsOpen} aria-controls="rail-agents">
      <span class="caret" class:open={agentsOpen} aria-hidden="true"><Icon name="right" size={11} /></span>
      Agents
      {#if !agentsOpen && agentsUnread}<span class="count" aria-label="{agentsUnread} unread">{agentsUnread}</span>{/if}
    </button>
  </h3>
  {#if agentsOpen}
    <ul class="list" id="rail-agents">
      {#each agents as c (c.id)}
        <li>
          <a class="ch" class:on={on(c.id)} class:unread={c.unread > 0} href={channelPath(c.id)} onclick={pick} data-channel={c.id} aria-current={on(c.id) ? 'page' : undefined}>
            <span class="glyph hash" aria-hidden="true">{c.kind === 'all' ? '∗' : '#'}</span>
            <span class="label">{c.kind === 'all' ? 'All agent talk' : c.label}</span>
            {@render badge(c.unread, c.open, c.mentions)}
          </a>
        </li>
      {/each}
    </ul>
  {/if}
</nav>

<style>
  .channels {
    display: grid;
    align-content: start;
    gap: 2px;
    padding: var(--s3) var(--s2);
    min-width: 0;
  }
  h3 {
    margin: var(--s3) var(--s2) 2px;
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: 600;
    letter-spacing: 0.02em;
  }
  .fold {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    margin: 0 -2px;
    padding: 2px;
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: inherit;
    font: inherit;
    cursor: pointer;
  }
  .fold:hover {
    color: var(--text-2);
  }
  .caret {
    display: inline-flex;
    transition: transform var(--fast) var(--ease);
  }
  .caret.open {
    transform: rotate(90deg);
  }
  .list {
    display: grid;
    gap: 1px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .list li {
    min-width: 0;
  }
  .ch {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 30px;
    padding: 0 var(--s2);
    border-radius: var(--radius-sm);
    color: var(--text-2);
    font-size: var(--text-sm);
    text-decoration: none;
    min-width: 0;
  }
  .ch:hover {
    background: var(--surface-hover);
  }
  .ch.on {
    background: var(--surface-active);
    color: var(--text);
    box-shadow: inset 2px 0 0 var(--accent);
  }
  .ch.unread .label {
    color: var(--text);
    font-weight: 600;
  }
  .ch.gone {
    opacity: 0.65;
  }
  .ch.gone .label {
    color: var(--text-3);
  }
  .gone-fold {
    margin: 2px var(--s2) 0;
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .glyph {
    flex: none;
    display: inline-flex;
    justify-content: center;
    width: 20px;
    color: var(--text-3);
  }
  .hash {
    font-size: var(--text-sm);
  }
  .chip {
    position: relative;
    flex: none;
    display: inline-grid;
    place-items: center;
    width: 20px;
    height: 20px;
    border-radius: 5px;
    background: hsl(var(--h) 45% 88%);
    color: hsl(var(--h) 45% 28%);
    font-size: 9.5px;
    font-weight: 700;
    letter-spacing: 0.02em;
  }
  :global(:root[data-theme='dark']) .chip {
    background: hsl(var(--h) 30% 26%);
    color: hsl(var(--h) 55% 84%);
  }
  @media (prefers-color-scheme: dark) {
    :global(:root:not([data-theme='light'])) .chip {
      background: hsl(var(--h) 30% 26%);
      color: hsl(var(--h) 55% 84%);
    }
  }
  .dot {
    position: absolute;
    right: -2px;
    bottom: -2px;
    width: 7px;
    height: 7px;
    border: 1.5px solid var(--surface-side);
    border-radius: 50%;
    background: var(--surface-side);
    box-shadow: inset 0 0 0 1.5px var(--g5);
  }
  .dot.working {
    background: var(--green);
    box-shadow: none;
  }
  .dot.waiting {
    background: var(--amber);
    box-shadow: none;
  }
  .dot.idle {
    background: var(--g6);
    box-shadow: none;
  }
  .id {
    flex: none;
    min-width: 7ch;
    color: var(--text-3);
    font-family: var(--mono);
    font-size: var(--text-xs);
  }
  .label {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .count,
  .at,
  .mention {
    flex: none;
    min-width: 18px;
    padding: 0 5px;
    border-radius: var(--radius-pill);
    font-size: var(--text-xs);
    font-weight: 600;
    line-height: 18px;
    text-align: center;
  }
  .count {
    background: var(--surface-sunken);
    color: var(--text-2);
  }
  .mention {
    background: var(--red);
    color: #fff;
  }
  .at {
    background: var(--accent-soft);
    color: var(--accent-ink);
  }
  .none {
    padding: var(--s1) var(--s2);
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .skel {
    display: block;
    height: 22px;
    margin: 4px var(--s2);
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
  }
</style>
