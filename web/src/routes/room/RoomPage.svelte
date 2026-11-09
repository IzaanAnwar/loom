<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { api } from '../../lib/api';
  import { clock } from '../../lib/clock.svelte';
  import { live } from '../../lib/live.svelte';
  import { navigate, route } from '../../lib/router.svelte';
  import { withParams } from '../../lib/query';
  import { STAGE_LABEL } from '../../lib/stages';
  import { throttle } from '../../lib/throttle';
  import { ui } from '../../lib/ui.svelte';
  import type { Channel, Pin, RoomFound, SessionCard, StreamPage, StreamPost } from '../../lib/types';
  import PageHeader from '../../shell/PageHeader.svelte';
  import Icon from '../../lib/icons/Icon.svelte';
  import Channels from './Channels.svelte';
  import Composer from './Composer.svelte';
  import Post from './Post.svelte';
  import Presence from './Presence.svelte';
  import ThreadPane from './ThreadPane.svelte';
  import { channelOf, channelPath, continues, isOwner, seqOf, sender, shownBefore, waited, type Draft } from './room';

  /** The room in three panes: channels (All, Needs you, repos, items), the channel's stream with threads folded
   *  to "3 replies", and who is here. Every section loads on its own; new messages append from the event stream. */
  let channels = $state<Channel[] | null>(null);
  let cards = $state<SessionCard[] | null>(null);
  let pins = $state<Pin[]>([]);
  let page = $state<StreamPage | null>(null);
  let posts = $state<StreamPost[]>([]);
  let older = $state<number | undefined>(undefined);
  let loadingOlder = $state(false);
  let streamError = $state<string | null>(null);
  /** The owner had read the channel up to here when they opened it: the "new" line sits after it. */
  let readMark = $state(0);
  let sheet = $state<'channels' | 'people' | null>(null);
  let pinsOpen = $state(false);
  let allWaits = $state(false);
  let query = $state('');
  let found = $state<RoomFound | null>(null);
  let scroller: HTMLElement | undefined = $state();
  let composer: Composer | undefined = $state();
  let threadPane: ThreadPane | undefined = $state();
  let searchEl: HTMLInputElement | undefined = $state();

  const channel = $derived(channelOf(route.path));
  const threadId = $derived(new URLSearchParams(route.search).get('thread'));
  const current = $derived(channels?.find((c) => c.id === channel));
  const title = $derived(channel === 'all' ? 'All' : (current?.kind === 'item' ? `${channel} ${current.label}` : (current?.label ?? channel)));
  const members = $derived((cards ?? []).map((c) => c.handle));
  const items = $derived((channels ?? []).filter((c) => c.kind === 'item').map((c) => ({ id: c.id, title: c.label })));
  const unreadTotal = $derived((channels ?? []).filter((c) => c.kind !== 'all').reduce((n, c) => n + c.unread, 0));
  const shownPins = $derived(pins.filter((p) => !p.work || p.work === channel));
  const hidden = $derived(shownBefore(posts, page?.refs ?? {}, current?.kind === 'item' ? channel : undefined));
  const firstNew = $derived(posts.find((p) => seqOf(p) > readMark && !isOwner(p))?.id);

  async function loadChannels() {
    channels = await api.roomChannels().catch(() => channels ?? []);
  }
  async function loadCards() {
    cards = await api.cards().catch(() => cards ?? []);
  }
  async function loadPins() {
    pins = await api.pins().catch(() => pins);
  }
  function atBottom() {
    return !scroller || scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 40;
  }
  async function toBottom() {
    await tick();
    if (scroller) scroller.scrollTop = scroller.scrollHeight;
  }

  /** The newest page, merged into what is shown: older pages stay, the newest posts are replaced or appended. */
  async function loadNewest(fresh: boolean) {
    const want = channel;
    const stick = fresh || atBottom();
    try {
      const p = await api.roomStream(want);
      if (want !== channel) return;
      page = p;
      if (fresh) {
        posts = p.posts;
        older = p.before;
        readMark = p.read_upto;
      } else {
        const from = p.posts.length ? seqOf(p.posts[0]) : Infinity;
        posts = [...posts.filter((x) => seqOf(x) < from), ...p.posts];
      }
      streamError = null;
      if (stick) {
        await toBottom();
        markRead();
      }
    } catch (e) {
      streamError = (e as Error).message;
    }
  }
  async function loadOlder() {
    if (!older || loadingOlder) return;
    loadingOlder = true;
    const want = channel;
    const h = scroller?.scrollHeight ?? 0;
    try {
      const p = await api.roomStream(want, older);
      if (want !== channel) return;
      posts = [...p.posts, ...posts];
      older = p.before;
      if (page) page = { ...page, refs: { ...p.refs, ...page.refs } };
      await tick();
      if (scroller) scroller.scrollTop += scroller.scrollHeight - h;
    } finally {
      loadingOlder = false;
    }
  }

  const latest = () => (posts.length ? seqOf(posts[posts.length - 1]) : 0);
  function markRead(all = false) {
    const id = all ? 'all' : channel;
    const upto = all ? undefined : latest();
    if (!all && (!upto || (current && current.unread === 0))) return;
    void api.roomRead(id, upto).then(() => {
      if (channels) channels = channels.map((c) => (all || c.id === id ? { ...c, unread: 0 } : c));
    });
  }

  onMount(() => {
    void live.start();
    void loadChannels();
    void loadCards();
    void loadPins();
    window.addEventListener('keydown', keys, true);
    return () => window.removeEventListener('keydown', keys, true);
  });
  $effect(() => {
    void channel;
    posts = [];
    page = null;
    older = undefined;
    found = null;
    void loadNewest(true);
  });

  const ASKER_GONE = new Set(['run.ended', 'run.lost', 'session.ended']);
  const msgLater = throttle(() => {
    void loadNewest(false);
    void loadChannels();
  }, 400);
  const cardsLater = throttle(() => void loadCards(), 2000);
  const pinsLater = throttle(() => void loadPins(), 1000);
  $effect(() => {
    const e = live.lastEvent;
    if (!e) return;
    if (e.type.startsWith('msg.')) msgLater();
    else if (/^(session|run|presence|claim)\./.test(e.type)) {
      cardsLater();
      // An asker that ended no longer waits: the strip and the channels' waiting counts drop it.
      if (ASKER_GONE.has(e.type)) msgLater();
    }
    else if (e.type.startsWith('pin.')) pinsLater();
  });

  function openThread(id: string | null) {
    navigate(`${route.path}${withParams(route.search, { thread: id })}`, true);
  }

  function defaults(): { to: string; work?: string } {
    if (current?.kind === 'item') return { to: 'all', work: channel };
    if (current?.kind === 'repo') return { to: channel };
    return { to: 'all' };
  }
  async function send(d: Draft): Promise<string | null> {
    const at = defaults();
    if (d.kind === 'pin') {
      await api.addPin({ text: d.text, kind: 'note', work: at.work });
      await loadPins();
      pinsOpen = true;
      return 'Pinned.';
    }
    if (d.kind === 'decide') {
      await live.resolveDecision(d.decision!, () => api.answer(d.decision!, d.text));
      return `Answered ${d.decision}.`;
    }
    const sent = await api.roomPost({ to: d.to ?? at.to, text: d.text, work: at.work, kind: d.kind, by: d.by });
    await loadNewest(false);
    await toBottom();
    return sent.note ?? (sent.recipients.length ? null : `${sent.id} waits: nobody matching ${sent.to} is here yet.`);
  }

  let searchTimer: ReturnType<typeof setTimeout> | undefined;
  function onSearch() {
    clearTimeout(searchTimer);
    const q = query.trim();
    if (q.length < 2) {
      found = null;
      return;
    }
    searchTimer = setTimeout(async () => {
      found = await api.roomSearch(q, current?.kind === 'item' ? channel : undefined).catch(() => null);
    }, 200);
  }

  /** j/k walk the posts, Enter or r opens the thread, [ and ] change channel, / searches, Esc closes or reads. */
  let lastG = 0;
  function keys(e: KeyboardEvent) {
    if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey || ui.modal || ui.help || ui.palette) return;
    const el = e.target as HTMLElement;
    if (el.closest('input, textarea, select, [contenteditable]')) {
      // Esc leaves a field (the composer's own suggestion list closes first); in the thread pane it closes the thread.
      if (e.key !== 'Escape' || el.closest('form')?.querySelector('[role="listbox"]')) return;
      e.preventDefault();
      if (threadId && el.closest('.right.thread')) openThread(null);
      else el.blur();
      return;
    }
    if (e.key === 'g') {
      lastG = Date.now();
      return;
    }
    if (Date.now() - lastG < 900) return;
    const list = [...document.querySelectorAll<HTMLElement>('.stream [data-post]')];
    const at = list.indexOf(document.activeElement as HTMLElement);
    const focusAt = (i: number) => {
      const t = list[Math.max(0, Math.min(list.length - 1, i))];
      t?.focus();
      t?.scrollIntoView({ block: 'nearest' });
    };
    const hop = (d: number) => {
      const ids = (channels ?? []).map((c) => c.id);
      const i = ids.indexOf(channel);
      const next = ids[(i + d + ids.length) % ids.length];
      if (next) navigate(channelPath(next));
    };
    const act: Record<string, () => void> = {
      j: () => focusAt(at < 0 ? list.length - 1 : at + 1),
      k: () => focusAt(at < 0 ? list.length - 1 : at - 1),
      Enter: () => at >= 0 && openThread(list[at].dataset.post!),
      r: () => {
        if (at >= 0) {
          openThread(list[at].dataset.post!);
          void tick().then(() => threadPane?.focus());
        } else composer?.focus();
      },
      '[': () => hop(-1),
      ']': () => hop(1),
      '/': () => searchEl?.focus(),
      Escape: () => {
        if (sheet) sheet = null;
        else if (threadId) openThread(null);
        else if (found) {
          query = '';
          found = null;
        }
        else markRead(e.shiftKey);
      },
    };
    const fn = act[e.key];
    if (!fn) return;
    e.preventDefault();
    e.stopPropagation();
    fn();
  }
</script>

{#snippet stream()}
  <div class="stream-col">
    <header class="ch-head">
      <button class="btn ghost small sheet-btn" onclick={() => (sheet = 'channels')} aria-label={unreadTotal ? `Channels, ${unreadTotal} unread` : 'Channels'}>
        <Icon name="list" size={13} /><span>Channels</span>{#if unreadTotal}<span class="dotn" title="{unreadTotal} unread">{unreadTotal} unread</span>{/if}
      </button>
      <h2 title={title}>{title}</h2>
      {#if current?.stage}<span class="stage">{STAGE_LABEL[current.stage]}</span>{/if}
      <span class="grow"></span>
      {#if shownPins.length}
        <button class="btn ghost small" onclick={() => (pinsOpen = !pinsOpen)} aria-expanded={pinsOpen}>Pinned {shownPins.length}</button>
      {/if}
      <button class="btn ghost small people-btn" onclick={() => (sheet = 'people')} aria-label="Who is here"><Icon name="team" size={13} /><span>People</span></button>
    </header>
    {#if pinsOpen && shownPins.length}
      <ul class="pins">
        {#each shownPins as p (p.id)}
          <li data-pin={p.id}>
            <span class="pk">{p.kind.replace('_', ' ')}</span><span class="pt">{p.text}</span>
            <button class="btn ghost icon small" onclick={() => api.removePin(p.id).then(loadPins)} aria-label="Unpin {p.id}"><Icon name="close" size={11} /></button>
          </li>
        {/each}
      </ul>
    {/if}
    {#if page?.waiting.length && !found}
      <ul class="waiting" aria-label="Waiting for a reply" data-waits>
        {#each allWaits ? page.waiting : page.waiting.slice(0, 3) as w (w.id)}
          <li>
            <button onclick={() => openThread(w.id)} data-waiting={w.id} title={w.text}>
              <span class="wt">waiting {waited(w.at, clock.now)}</span>
              <strong class="ww">{w.who || sender(w)}</strong>
              <span class="wx">{w.text}</span>
            </button>
          </li>
        {/each}
        {#if page.waiting.length > 3}
          <li class="wmore"><button onclick={() => (allWaits = !allWaits)} aria-expanded={allWaits}>{allWaits ? 'Fewer' : `All waits (${page.waiting.length})`}</button></li>
        {/if}
      </ul>
    {/if}
    <div class="stream" bind:this={scroller} onscroll={() => {
      if (scroller && scroller.scrollTop < 60) void loadOlder();
      if (atBottom()) markRead();
    }}>
      {#if found}
        <div class="found-h">
          <strong>Search “{found.query}”</strong>
          <button class="btn ghost small" onclick={() => ((query = ''), (found = null))}>Clear</button>
        </div>
        {#each found.pins as p (p.id)}<p class="hit">Pinned: {p.text}</p>{/each}
        {#each found.artefacts as a (a.id)}<p class="hit"><a href="/api/artefacts/{a.id}/file" target="_blank" rel="noopener">{a.id} {a.name}</a></p>{/each}
        {#each found.messages as m (m.id)}<Post {m} refs={page?.refs ?? {}} onthread={() => openThread(m.id)} open />{/each}
        {#if !found.messages.length && !found.pins.length && !found.artefacts.length}<p class="empty">Nothing in the room mentions that.</p>{/if}
      {:else if !page && !streamError}
        <div aria-hidden="true">{#each [0, 1, 2, 3] as i (i)}<div class="skel"></div>{/each}</div>
      {:else}
        {#if streamError}<p class="err" role="alert">{streamError}</p>{/if}
        {#if older}<button class="btn ghost small older" onclick={loadOlder} disabled={loadingOlder}>{loadingOlder ? 'Loading…' : 'Older messages'}</button>{/if}
        {#each posts as p, i (p.id)}
          {#if p.id === firstNew && i > 0}<div class="new-line" role="separator" aria-label="New since you last read"><span>New</span></div>{/if}
          <Post
            m={p}
            refs={page?.refs ?? {}}
            head={!continues(posts[i - 1], p) || p.id === firstNew}
            replies={p.replies}
            repliers={p.repliers}
            lastReplyAt={p.last_reply_at}
            open={p.open}
            hide={hidden[i]}
            onthread={() => openThread(p.id)}
          />
        {:else}
          <p class="empty">{channel === 'owner' ? 'Nothing waits for you here. Messages to you land in this channel.' : 'No messages here yet.'}</p>
        {/each}
      {/if}
    </div>
    <div class="dock">
      <Composer bind:this={composer} id="room-text" label="Message the room as the owner" placeholder={current?.kind === 'item' ? `Write on ${channel} as the owner` : `Message ${title}`} {members} {items} onsend={send} />
    </div>
  </div>
{/snippet}

<main class="page room" data-page="room">
  <PageHeader title="Room" icon="comment">
    <label class="search">
      <Icon name="search" size={13} />
      <input bind:this={searchEl} type="search" placeholder="Search" bind:value={query} oninput={onSearch} aria-label="Search the room" />
    </label>
  </PageHeader>
  <div class="panes" class:threaded={!!threadId}>
    <aside class="left" class:sheet-on={sheet === 'channels'} aria-label="Channels pane">
      <div class="sheet-head"><strong>Channels</strong><button class="btn ghost icon small" onclick={() => (sheet = null)} aria-label="Close"><Icon name="close" size={13} /></button></div>
      <Channels {channels} current={channel} onpick={() => (sheet = null)} />
    </aside>
    {@render stream()}
    {#if threadId}
      <aside class="right thread" aria-label="Thread pane">
        <ThreadPane bind:this={threadPane} id={threadId} refs={page?.refs ?? {}} {members} {items} onclose={() => openThread(null)} />
      </aside>
    {:else}
      <aside class="right" class:sheet-on={sheet === 'people'} aria-label="People pane">
        <div class="sheet-head"><strong>Who is here</strong><button class="btn ghost icon small" onclick={() => (sheet = null)} aria-label="Close"><Icon name="close" size={13} /></button></div>
        <Presence {cards} />
      </aside>
    {/if}
    {#if sheet}<button class="scrim" aria-label="Close" onclick={() => (sheet = null)}></button>{/if}
  </div>
</main>

<style>
  .room {
    display: flex;
    flex-direction: column;
    height: calc(100% - var(--banner-h, 0px));
    min-height: 0;
  }
  .panes {
    position: relative;
    flex: 1;
    min-height: 0;
    /* The closed sheets wait just off-screen; they mustn't widen the page. */
    overflow: clip;
    display: grid;
    grid-template-columns: 232px minmax(0, 1fr) 272px;
  }
  .panes.threaded {
    grid-template-columns: 232px minmax(0, 1fr) minmax(320px, 400px);
  }
  .left,
  .right {
    min-height: 0;
    overflow: auto;
    background: var(--surface-side);
  }
  .left {
    border-right: 1px solid var(--line);
  }
  .right {
    border-left: 1px solid var(--line);
  }
  .right.thread {
    overflow: hidden;
    background: var(--surface-app);
  }
  .sheet-head,
  .sheet-btn,
  .people-btn,
  .scrim {
    display: none;
  }
  .stream-col {
    display: flex;
    flex-direction: column;
    min-height: 0;
    min-width: 0;
  }
  .ch-head {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 40px;
    padding: 0 var(--s4);
    border-bottom: 1px solid var(--line);
    min-width: 0;
  }
  .ch-head h2 {
    margin: 0;
    min-width: 0;
    font-size: var(--text-sm);
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .stage {
    flex: none;
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .grow {
    flex: 1;
  }
  .dotn {
    margin-left: 4px;
    font-size: var(--text-xs);
    font-weight: 600;
  }
  .pins {
    display: grid;
    gap: 2px;
    margin: 0;
    padding: var(--s2) var(--s4);
    list-style: none;
    border-bottom: 1px solid var(--line);
    background: var(--surface);
  }
  .pins li {
    display: flex;
    align-items: center;
    gap: var(--s2);
    font-size: var(--text-xs);
    min-width: 0;
  }
  .pk {
    flex: none;
    color: var(--text-3);
  }
  .pt {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .waiting {
    display: grid;
    gap: 1px;
    margin: 0;
    padding: var(--s1) var(--s3);
    list-style: none;
    border-bottom: 1px solid var(--line);
    background: var(--surface);
    max-height: 40vh;
    overflow-y: auto;
  }
  .waiting li {
    min-width: 0;
  }
  .waiting button {
    display: flex;
    align-items: baseline;
    gap: var(--s2);
    width: 100%;
    min-width: 0;
    padding: 3px var(--s1);
    border: 0;
    background: none;
    color: var(--text);
    font: inherit;
    font-size: var(--text-xs);
    text-align: left;
    cursor: pointer;
  }
  .wt {
    flex: none;
    min-width: 10ch;
    color: var(--amber-ink);
    font-variant-numeric: tabular-nums;
  }
  .ww {
    flex: none;
    max-width: 40%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .wx {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .wmore button {
    color: var(--accent-ink);
  }
  .stream {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: var(--s2) 0 var(--s3);
  }
  .older {
    display: block;
    margin: var(--s1) auto var(--s2);
  }
  .new-line {
    display: flex;
    align-items: center;
    gap: var(--s2);
    margin: var(--s2) var(--s4);
    color: var(--accent-ink);
    font-size: var(--text-xs);
    font-weight: 600;
  }
  .new-line::after {
    content: '';
    flex: 1;
    border-top: 1px solid var(--accent);
  }
  .dock {
    padding: var(--s2) var(--s4) var(--s3);
  }
  .found-h {
    display: flex;
    align-items: center;
    gap: var(--s2);
    padding: 0 var(--s4) var(--s2);
    font-size: var(--text-sm);
  }
  .hit,
  .empty,
  .err {
    margin: var(--s2) var(--s4);
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .err {
    color: var(--red-ink);
  }
  .skel {
    height: 44px;
    margin: var(--s2) var(--s4);
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
  }
  .search {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 0 var(--s2);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-sm);
    background: var(--control-bg);
    color: var(--text-2);
    min-width: 0;
  }
  .search input {
    border: 0;
    background: transparent;
    width: min(28ch, 40vw);
    min-height: 30px;
    color: var(--text);
    font: inherit;
    font-size: var(--text-sm);
    outline: none;
  }

  @media (max-width: 1100px) {
    .panes,
    .panes.threaded {
      grid-template-columns: 220px minmax(0, 1fr);
    }
    .people-btn {
      display: inline-flex;
    }
    .right {
      position: absolute;
      inset: 0 0 0 auto;
      z-index: 6;
      width: min(340px, 92vw);
      transform: translateX(100%);
      visibility: hidden;
      transition: transform var(--medium) var(--ease);
      box-shadow: var(--shadow-float);
    }
    .right.thread,
    .right.sheet-on {
      transform: none;
      visibility: visible;
    }
    .right.thread {
      width: min(420px, 100vw);
    }
    .sheet-head {
      display: flex;
      align-items: center;
      justify-content: space-between;
      padding: var(--s2) var(--s3);
      border-bottom: 1px solid var(--line);
    }
    .scrim {
      display: block;
      position: absolute;
      inset: 0;
      z-index: 5;
      border: 0;
      background: var(--scrim);
    }
  }
  @media (max-width: 760px) {
    .panes,
    .panes.threaded {
      grid-template-columns: minmax(0, 1fr);
    }
    .sheet-btn {
      display: inline-flex;
    }
    .left {
      position: absolute;
      inset: 0 auto 0 0;
      z-index: 6;
      width: min(300px, 86vw);
      transform: translateX(-100%);
      visibility: hidden;
      transition: transform var(--medium) var(--ease);
      box-shadow: var(--shadow-float);
    }
    .left.sheet-on {
      transform: none;
      visibility: visible;
    }
    .ch-head,
    .dock {
      padding-left: var(--s3);
      padding-right: var(--s3);
    }
    .search input {
      width: 34vw;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .left,
    .right {
      transition: none;
    }
  }
</style>
