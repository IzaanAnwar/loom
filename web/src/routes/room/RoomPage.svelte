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
  import type { Channel, ItemStatus, OwnerRoom, Pin, Reach, RoomFound, SessionCard, StreamPage, StreamPost, Uploaded } from '../../lib/types';
  import PageHeader from '../../shell/PageHeader.svelte';
  import Icon from '../../lib/icons/Icon.svelte';
  import Channels from './Channels.svelte';
  import Composer from './Composer.svelte';
  import DeskView from './DeskView.svelte';
  import Divider from './Divider.svelte';
  import OwnerView from './OwnerView.svelte';
  import Post from './Post.svelte';
  import Presence from './Presence.svelte';
  import StatusCard from './StatusCard.svelte';
  import Switcher from './Switcher.svelte';
  import ThreadPane from './ThreadPane.svelte';
  import { channelPath, continues, deskPath, isOwner, sameDay, seqOf, sender, shownBefore, viewOf, waited, type Draft, type Place } from './room';

  /** The room opens on the owner's view (LOOM-316): Overview (what needs you, your desk, items in play and what
   *  changed since you looked), Needs you, a private desk thread per session, item channels with a status card,
   *  and the agents' own channels folded under Agents, quiet about loom's notices unless asked. Each section loads
   *  on its own; new messages and facts arrive from the event stream. */
  let channels = $state<Channel[] | null>(null);
  let cards = $state<SessionCard[] | null>(null);
  let teammates = $state<{ id: string; name: string }[]>([]);
  let pins = $state<Pin[]>([]);
  let owner = $state<OwnerRoom | null>(null);
  let inPlay = $state<ItemStatus[] | null>(null);
  let ownerError = $state<string | null>(null);
  let status = $state<ItemStatus | null>(null);
  /** Who a message in this item's channel reaches now. */
  let reach = $state<Reach | null>(null);
  let page = $state<StreamPage | null>(null);
  let posts = $state<StreamPost[]>([]);
  let older = $state<number | undefined>(undefined);
  let loadingOlder = $state(false);
  let streamError = $state<string | null>(null);
  let notices = $state(false);
  /** The owner had read the channel up to here when they opened it: the "new" line sits after it. */
  let readMark = $state(0);
  let sheet = $state<'channels' | 'people' | null>(null);
  let switcher = $state(false);
  let pinsOpen = $state(false);
  let allWaits = $state(false);
  let query = $state('');
  let found = $state<RoomFound | null>(null);
  let scroller: HTMLElement | undefined = $state();
  let composer: Composer | undefined = $state();
  let threadPane: ThreadPane | undefined = $state();
  let searchEl: HTMLInputElement | undefined = $state();

  const view = $derived(viewOf(route.path));
  const channel = $derived(view.kind === 'channel' ? view.id : null);
  const threadId = $derived(new URLSearchParams(route.search).get('thread'));
  const current = $derived(channel ? channels?.find((c) => c.id === channel) : undefined);
  const isItem = $derived(!!channel && channel !== 'all' && !channel.startsWith('repo:'));
  const deskThread = $derived(view.kind === 'desk' ? owner?.desk.find((t) => t.desk === view.id) : undefined);
  const title = $derived(
    view.kind === 'overview'
      ? 'Overview'
      : view.kind === 'needs'
        ? 'Needs you'
        : view.kind === 'desk'
          ? (view.id === 'all' ? 'Everyone' : (deskThread?.label ?? 'Desk'))
          : channel === 'all'
            ? 'All agent talk'
            : current?.kind === 'item'
              ? `${channel} ${current.label}`
              : (current?.label ?? channel ?? ''),
  );
  const topic = $derived(
    view.kind === 'desk' ? (view.id === 'all' ? 'Your words to every session' : 'Private: you and this session') : view.kind === 'channel' && !isItem ? 'Agents talking to each other' : '',
  );
  const members = $derived((cards ?? []).map((c) => c.handle));
  const active = $derived(new Map((cards ?? []).map((c) => [c.session_id, c.status])));
  const items = $derived((channels ?? []).filter((c) => c.kind === 'item').map((c) => ({ id: c.id, title: c.label })));
  const needsCount = $derived(owner ? owner.now.needs.count : null);
  const goneDesks = $derived(new Set((owner?.desk ?? []).filter((t) => t.gone).map((t) => t.desk)));
  const unreadTotal = $derived(
    (channels ?? []).filter((c) => c.kind === 'item').reduce((n, c) => n + c.unread, 0) + (owner?.desk ?? []).reduce((n, t) => n + t.unread, 0),
  );
  const shownPins = $derived(pins.filter((p) => !p.work || p.work === channel));
  const hidden = $derived(shownBefore(posts, page?.refs ?? {}, isItem && channel ? channel : undefined));
  const firstNew = $derived(posts.find((p) => seqOf(p) > readMark && !isOwner(p))?.id);
  const places = $derived<Place[]>([
    { href: '/room', label: 'Overview', hint: 'what needs you, your desk, items in play', group: 'You' },
    { href: '/room/owner', label: 'Needs you', hint: 'decisions, approvals, tasks', group: 'You', badge: needsCount ?? undefined },
    ...(owner?.desk ?? []).map((t) => ({ href: deskPath(t.desk), label: t.label, hint: t.last ?? (t.live ? 'running' : 'not running'), group: 'Desk', badge: t.unread || undefined })),
    ...(channels ?? []).filter((c) => c.kind === 'item').map((c) => ({ href: channelPath(c.id), label: c.id, hint: c.label, group: 'Item', badge: c.unread || undefined })),
    ...(channels ?? []).filter((c) => c.kind === 'all' || c.kind === 'repo').map((c) => ({ href: channelPath(c.id), label: c.kind === 'all' ? 'All agent talk' : `#${c.label}`, hint: 'agents', group: 'Agents', badge: c.unread || undefined })),
  ]);

  async function loadChannels() {
    channels = await api.roomChannels().catch(() => channels ?? []);
  }
  async function loadCards() {
    cards = await api.cards().catch(() => cards ?? []);
  }
  async function loadPins() {
    pins = await api.pins().catch(() => pins);
  }
  async function loadOwner() {
    try {
      owner = await api.roomOwner();
      ownerError = null;
    } catch (e) {
      ownerError = (e as Error).message;
    }
  }
  async function loadItems() {
    inPlay = await api.roomItems().catch(() => inPlay ?? []);
  }
  async function loadStatus(id: string, markSeen: boolean) {
    const s = await api.roomStatus(id).catch(() => null);
    if (channel !== id) return;
    status = s;
    if (markSeen && s?.changed) void api.roomSeen(id).catch(() => undefined);
    if (id.startsWith('shared:')) return;
    const t = await api.roomThread(id).catch(() => null);
    if (channel === id) reach = t?.reaches ?? null;
  }
  /** Who the composer's message goes to, as the item's address resolves now. */
  function reachTarget(): string | undefined {
    if (!isItem || !channel) return undefined;
    if (channel.startsWith('shared:')) return `every session (a teammate's shared item, ${channel})`;
    if (!reach) return `the sessions on ${channel}`;
    if (!reach.members.length) return `nobody on ${channel} now: it waits for the next session that takes it`;
    return `${reach.members.map((m) => m.handle).join(', ')} (on ${channel}); nobody else`;
  }
  async function seen(work?: string) {
    await api.roomSeen(work).catch(() => undefined);
    await Promise.all([loadOwner(), loadItems()]);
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
    if (!want) return;
    const stick = fresh || atBottom();
    try {
      const p = await api.roomStream(want, undefined, notices);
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
    if (!older || loadingOlder || !channel) return;
    loadingOlder = true;
    const want = channel;
    const h = scroller?.scrollHeight ?? 0;
    try {
      const p = await api.roomStream(want, older, notices);
      if (want !== channel) return;
      posts = [...p.posts, ...posts];
      older = p.before;
      olderFailed = false;
      if (page) page = { ...page, refs: { ...p.refs, ...page.refs } };
      await tick();
      if (scroller) scroller.scrollTop += scroller.scrollHeight - h;
    } catch {
      // A failed page stops the automatic paging until the owner asks again (no retry loop).
      if (want === channel) olderFailed = true;
    } finally {
      loadingOlder = false;
    }
  }

  const latest = () => (posts.length ? seqOf(posts[posts.length - 1]) : 0);
  function markRead(all = false) {
    // Scrolling to the bottom of a filtered stream has not shown the hidden posts: only an explicit mark reads them.
    if (!all && filter !== 'all') return;
    const id = all ? 'all' : channel;
    if (!id) return;
    const upto = all ? undefined : latest();
    if (!all && (!upto || (current && current.unread === 0))) return;
    void api.roomRead(id, upto).then(() => {
      if (channels) channels = channels.map((c) => (all || c.id === id ? { ...c, unread: 0 } : c));
    });
  }
  function deskRead(id: string) {
    if (owner) owner = { ...owner, desk: owner.desk.map((t) => (t.id === id ? { ...t, unread: 0 } : t)) };
  }

  onMount(() => {
    void live.start();
    void loadChannels();
    void loadCards();
    void loadPins();
    void loadOwner();
    void api
      .team()
      .then((t) => (teammates = t.people.filter((p) => !p.self).map((p) => ({ id: p.id, name: p.name }))))
      .catch(() => {});
    window.addEventListener('keydown', keys, true);
    return () => window.removeEventListener('keydown', keys, true);
  });
  $effect(() => {
    void channel;
    void notices;
    posts = [];
    page = null;
    older = undefined;
    found = null;
    status = null;
    reach = null;
    if (channel) void loadNewest(true);
    if (view.kind === 'overview' && !inPlay) void loadItems();
    if (channel && isItem) void loadStatus(channel, true);
  });

  const ASKER_GONE = new Set(['run.ended', 'run.lost', 'session.ended']);
  const ROOM_QUIET = new Set(['run.usage', 'session.process']);
  const msgLater = throttle(() => {
    void loadNewest(false);
    void loadChannels();
  }, 400);
  const ownerLater = throttle(() => void loadOwner(), 1500);
  /** Status cards read each item's proofs: they refresh on facts that move an item, not on every message. */
  const itemsLater = throttle(() => {
    if (view.kind === 'overview') void loadItems();
    if (channel && isItem) void loadStatus(channel, false);
  }, 4000);
  const cardsLater = throttle(() => void loadCards(), 2000);
  const pinsLater = throttle(() => void loadPins(), 1000);
  $effect(() => {
    const e = live.lastEvent;
    // A usage sample or a process note changes no card, desk or item here; busy sessions send them every few seconds.
    if (!e || ROOM_QUIET.has(e.type)) return;
    if (e.type.startsWith('msg.')) {
      msgLater();
      ownerLater();
    } else if (/^(session|run|presence|claim)\./.test(e.type)) {
      cardsLater();
      // An asker that ended no longer waits: the strip and the channels' waiting counts drop it.
      if (ASKER_GONE.has(e.type)) msgLater();
      if (/^(run|session)\./.test(e.type)) {
        ownerLater();
        itemsLater();
      }
    } else if (e.type.startsWith('pin.')) pinsLater();
    else if (/^(decision|work|pr|evidence|release|council|deploy|commit)\./.test(e.type)) {
      ownerLater();
      itemsLater();
    }
  });

  function openThread(id: string | null) {
    navigate(`${route.path}${withParams(route.search, { thread: id })}`, true);
  }

  function defaults(): { to: string; work?: string } {
    // An item's channel reaches the sessions on that item (`work:<ID>`), never the whole room; a teammate's shared
    // item has no local sessions, so it keeps its old address.
    if (current?.kind === 'item' || isItem) {
      if (channel && !channel.startsWith('shared:')) return { to: `work:${channel}`, work: channel };
      return { to: 'all', work: channel ?? undefined };
    }
    if (current?.kind === 'repo') return { to: channel! };
    return { to: 'all' };
  }
  async function send(d: Draft, files: Uploaded[]): Promise<string | null> {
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
    const refs = files.map((f) => ({ name: f.name, sha256: f.sha256, ext: f.ext }));
    const sent = await api.roomPost({ to: d.to ?? at.to, text: d.text, work: at.work, kind: d.kind, by: d.by, files: refs });
    await loadNewest(false);
    await toBottom();
    return sent.note ?? (sent.recipients.length ? null : `${sent.id} waits: nobody matching ${sent.to} is here yet.`);
  }

  /** On a phone the room's search row is hidden until the channel bar's search opens it (one bar fewer). */
  let searching = $state(false);
  async function jump() {
    if (!window.matchMedia('(max-width: 760px)').matches) {
      switcher = true;
      return;
    }
    searching = !searching;
    await tick();
    if (searching) searchEl?.focus();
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
      found = await api.roomSearch(q, isItem && channel ? channel : undefined).catch(() => null);
      if (found && !channel) navigate(channelPath('all'));
    }, 200);
  }

  /** ⌘K jumps anywhere in the room; j/k walk the posts, Enter or r opens the thread, [ and ] change channel, /
   *  searches, Esc closes or reads. */
  let lastG = 0;
  function keys(e: KeyboardEvent) {
    if (e.key.toLowerCase() === 'k' && (e.metaKey || e.ctrlKey) && !ui.modal && !ui.help) {
      e.preventDefault();
      e.stopPropagation();
      switcher = !switcher;
      return;
    }
    if (switcher) return;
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
      const hrefs = places.map((p) => p.href);
      const i = hrefs.indexOf(route.path);
      const next = hrefs[(i + d + hrefs.length) % hrefs.length];
      if (next) navigate(next);
    };
    const act: Record<string, () => void> = {
      j: () => focusAt(at < 0 ? list.length - 1 : at + 1),
      k: () => focusAt(at < 0 ? list.length - 1 : at - 1),
      Enter: () => at >= 0 && !!channel && openThread(list[at].dataset.post!),
      r: () => {
        if (at >= 0 && channel) {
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
  /** LOOM-580: the stream narrowed to what is for the owner: requests and hand-overs, or messages that name them. */
  let filter = $state<'all' | 'requests' | 'me'>('all');
  /** The server says which posts name the owner (the same rule as the channel's mention count). */
  const forMe = (p: { to: string; for_owner?: boolean }) => p.to === 'owner' || p.for_owner === true;
  const shownPosts = $derived(
    filter === 'all' ? posts : posts.filter((p) => (filter === 'requests' ? p.kind === 'request' || p.kind === 'handoff' : forMe(p))),
  );
  // A filtered stream short enough not to scroll never reaches the top: load older pages until it fills, ends,
  // fails, or has read AUTO_PAGES pages for this filter (then "Older messages" goes on by hand).
  const AUTO_PAGES = 10;
  let olderFailed = $state(false);
  let autoPages = 0;
  $effect(() => {
    void filter;
    void channel;
    void notices;
    autoPages = 0;
    olderFailed = false;
  });
  $effect(() => {
    if (filter !== 'all' && shownPosts.length < 20 && older && !loadingOlder && !olderFailed && autoPages < AUTO_PAGES) {
      autoPages += 1;
      void loadOlder();
    }
  });
</script>

{#snippet header()}
  <header class="ch-head">
    <button class="btn ghost small sheet-btn" onclick={() => (sheet = 'channels')} aria-label={unreadTotal ? `Channels, ${unreadTotal} unread` : 'Channels'}>
      <Icon name="list" size={13} /><span>Channels</span>{#if unreadTotal}<span class="dotn" title="{unreadTotal} unread">{unreadTotal}</span>{/if}
    </button>
    <h2 title={title}>{title}</h2>
    {#if current?.stage}<span class="stage">{STAGE_LABEL[current.stage]}</span>{/if}
    {#if topic}<span class="topic">{topic}</span>{/if}
    <span class="grow"></span>
    {#if channel && !isItem}
      <button class="btn ghost small" onclick={() => (notices = !notices)} aria-pressed={notices} title="loom's own notices (overlaps, escalations) stay quiet unless you ask">
        {notices ? 'Hide loom notices' : `Show loom notices${page?.notices_hidden ? ` (${page.notices_hidden})` : ''}`}
      </button>
    {/if}
    {#if channel && shownPins.length}
      <button class="btn ghost small" onclick={() => (pinsOpen = !pinsOpen)} aria-expanded={pinsOpen}>Pinned {shownPins.length}</button>
    {/if}
    <button class="btn ghost small jump" onclick={jump} aria-label="Jump to (⌘K)" title="Jump to (⌘K)"><Icon name="search" size={13} /><span class="kbd">⌘K</span></button>
    <button class="btn ghost small people-btn" onclick={() => (sheet = 'people')} aria-label="Who is here"><Icon name="team" size={13} /><span>People</span></button>
  </header>
{/snippet}

{#snippet stream()}
  <div class="stream-col">
    {@render header()}
    {#if view.kind === 'overview' || view.kind === 'needs'}
      <div class="stream owner-scroll"><OwnerView data={owner} items={inPlay} error={ownerError} mode={view.kind} onchange={loadOwner} onseen={seen} /></div>
    {:else if view.kind === 'desk'}
      <DeskView id={view.id} {members} {items} onread={deskRead} />
    {:else}
      {#if isItem && status}<div class="status-wrap"><StatusCard {status} inChannel /></div>{/if}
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
      {#if !found}
        <div class="filters" role="radiogroup" aria-label="Show">
          {#each [{ k: 'all', l: 'Everything' }, { k: 'requests', l: 'Requests' }, { k: 'me', l: 'For you' }] as const as f (f.k)}
            <label class:on={filter === f.k}><input type="radio" name="room-filter" checked={filter === f.k} onchange={() => (filter = f.k)} />{f.l}</label>
          {/each}
          {#if filter !== 'all'}<span class="fcount">{shownPosts.length} of {posts.length}</span>{/if}
        </div>
      {/if}
      <div class="stream chat" bind:this={scroller} onscroll={() => {
        if (scroller && scroller.scrollTop < 60) void loadOlder();
        if (atBottom()) markRead();
      }}>
        <div class="fill" aria-hidden="true"></div>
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
          {#if streamError}<p class="err" role="alert">{streamError} <button class="btn ghost small" onclick={() => loadNewest(true)}>Try again</button></p>{/if}
          {#if older}<button class="btn ghost small older" onclick={loadOlder} disabled={loadingOlder}>{loadingOlder ? 'Loading…' : 'Older messages'}</button>{/if}
          {#each shownPosts as p, i (p.id)}
            {#if !sameDay(shownPosts[i - 1], p)}<Divider at={p.at} />{/if}
            {#if p.id === firstNew && i > 0}<Divider unread />{/if}
            <Post
              m={p}
              refs={page?.refs ?? {}}
              head={!continues(shownPosts[i - 1], p) || p.id === firstNew}
              replies={p.replies}
              repliers={p.repliers}
              lastReplyAt={p.last_reply_at}
              open={p.open}
              hide={filter === 'all' ? hidden[i] : undefined}
              onthread={() => openThread(p.id)}
            />
          {:else}
            {#if !streamError}
              <div class="empty-state">
                <strong>{isItem ? `Nobody has written on ${channel} yet` : 'No agent talk here yet'}</strong>
                <p>{isItem ? 'Write here and the sessions working on the item read it as your words; nobody else does.' : 'Sessions and their subagents talk here; your own lines are on your desk.'}</p>
              </div>
            {/if}
          {/each}
        {/if}
      </div>
      <div class="dock">
        <Composer bind:this={composer} id="room-text" label="Message the room as the owner" placeholder={isItem ? `Write on ${channel} as the owner` : `Message ${title}`} {members} {teammates} {items} target={reachTarget()} onsend={send} />
      </div>
    {/if}
  </div>
{/snippet}

<svelte:document onvisibilitychange={() => document.visibilityState === 'visible' && ownerLater()} />

<main class="page room" class:searching data-page="room">
  <PageHeader title="Room" icon="comment">
    <label class="search">
      <Icon name="search" size={13} />
      <input bind:this={searchEl} type="search" placeholder="Search" bind:value={query} oninput={onSearch} aria-label="Search the room" />
    </label>
  </PageHeader>
  <div class="panes" class:threaded={!!threadId}>
    <aside class="left" class:sheet-on={sheet === 'channels'} aria-label="Channels pane">
      <div class="sheet-head"><strong>Room</strong><button class="btn ghost icon small" onclick={() => (sheet = null)} aria-label="Close"><Icon name="close" size={13} /></button></div>
      <Channels {channels} desk={owner?.desk ?? null} needs={needsCount} {view} {active} onpick={() => (sheet = null)} />
    </aside>
    {@render stream()}
    {#if threadId}
      <aside class="right thread" aria-label="Thread pane">
        <ThreadPane bind:this={threadPane} id={threadId} refs={page?.refs ?? {}} {members} {items} onclose={() => openThread(null)} />
      </aside>
    {:else}
      <aside class="right" class:sheet-on={sheet === 'people'} aria-label="People pane">
        <div class="sheet-head"><strong>Who is here</strong><button class="btn ghost icon small" onclick={() => (sheet = null)} aria-label="Close"><Icon name="close" size={13} /></button></div>
        <Presence {cards} gone={goneDesks} />
      </aside>
    {/if}
    {#if sheet}<button class="scrim" aria-label="Close" onclick={() => (sheet = null)}></button>{/if}
  </div>
</main>
{#if switcher}<Switcher {places} onclose={() => (switcher = false)} />{/if}

<style>
  .filters {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 6px var(--s3) 6px calc(var(--s3) + 4px);
    border-bottom: 1px solid var(--line);
    font-size: var(--text-xs);
  }
  .filters label {
    padding: 2px 10px;
    border-radius: var(--radius-pill);
    color: var(--text-2);
    cursor: pointer;
  }
  .filters label.on {
    background: var(--accent-soft);
    color: var(--text);
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  .filters label:has(input:focus-visible) {
    outline: 2px solid var(--accent);
  }
  .filters input {
    position: absolute;
    opacity: 0;
    pointer-events: none;
  }
  .fcount {
    margin-left: auto;
    color: var(--text-2);
  }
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
  .topic {
    min-width: 0;
    color: var(--text-3);
    font-size: var(--text-xs);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .kbd {
    font-family: var(--mono);
    font-size: 10px;
    color: var(--text-3);
  }
  .owner-scroll {
    padding: 0;
  }
  .status-wrap {
    padding: var(--s2) var(--s4);
    border-bottom: 1px solid var(--line);
  }
  .empty-state {
    display: grid;
    gap: 4px;
    margin: var(--s6) auto;
    max-width: 46ch;
    padding: 0 var(--s4);
    text-align: center;
    color: var(--text-2);
    font-size: var(--text-sm);
  }
  .empty-state p {
    margin: 0;
    color: var(--text-3);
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
  /* Like any chat, a short thread sits on the composer, not at the top of the pane. */
  .chat {
    display: flex;
    flex-direction: column;
  }
  .fill {
    flex: 1 0 0;
  }
  .older {
    display: block;
    align-self: center;
    margin: var(--s1) auto var(--s2);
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
    /* On a phone the channel bar has search and the app bar names the page: no third bar. */
    .room:not(.searching) > :global(header.bar) {
      display: none;
    }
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
    .dock,
    .status-wrap {
      padding-left: var(--s3);
      padding-right: var(--s3);
    }
    .topic,
    .jump .kbd {
      display: none;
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
