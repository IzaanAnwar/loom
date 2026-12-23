<script lang="ts">
  import { tick } from 'svelte';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { throttle } from '../../lib/throttle';
  import type { DeskPage, StreamPost, Uploaded } from '../../lib/types';
  import Composer from './Composer.svelte';
  import Divider from './Divider.svelte';
  import Post from './Post.svelte';
  import { continues, isOwner, sameDay, seqOf, type Draft } from './room';

  /** A desk thread (LOOM-316): the owner and one session in private, or the owner's words to everyone. It reads as
   *  one conversation, replies inline. What the owner sends here reaches the session as the owner's, through the
   *  room's inbox and the wake path; files go as paths the session reads. */
  let {
    id,
    members,
    items,
    onread,
  }: { id: string; members: string[]; items: { id: string; title: string }[]; onread: (channel: string) => void } = $props();

  let page = $state<DeskPage | null>(null);
  let error = $state<string | null>(null);
  let replyTo = $state<string | null>(null);
  let scroller: HTMLElement | undefined = $state();
  let composer: Composer | undefined = $state();

  /** What is shown: the newest page, with any older pages the owner scrolled back to in front of it. */
  let shown = $state<StreamPost[]>([]);
  let older = $state<number | undefined>(undefined);
  let loadingOlder = $state(false);
  /** Where the owner had read to when the thread opened: the New line sits after it. */
  let readMark = $state(0);
  const posts = $derived(shown);
  const firstNew = $derived(posts.find((p) => seqOf(p) > readMark && !isOwner(p))?.id);
  const byId = $derived(new Map(posts.map((p) => [p.id, p])));
  const everyone = $derived(id === 'all');
  const target = $derived(page ? (everyone ? 'every session' : `${page.label}, privately`) : undefined);

  async function load(fresh: boolean) {
    const want = id;
    try {
      const stick = fresh || atBottom();
      const p = await api.deskThread(want);
      if (want !== id) return;
      // A live refresh keeps the older pages shown, so it keeps their links too (review r2 N1).
      page = fresh || !page ? p : { ...p, refs: { ...page.refs, ...p.refs } };
      const newest = p.messages as StreamPost[];
      if (fresh) {
        shown = newest;
        older = p.before;
        readMark = p.read_upto;
      } else {
        const from = newest.length ? seqOf(newest[0]) : Infinity;
        shown = [...shown.filter((m) => seqOf(m) < from), ...newest];
      }
      error = null;
      if (stick) {
        await tick();
        if (scroller) scroller.scrollTop = scroller.scrollHeight;
      }
      const last = p.messages.at(-1);
      if (last && seqOf(last) > p.read_upto) {
        await api.roomRead(p.id, seqOf(last)).catch(() => undefined);
        onread(p.id);
      }
    } catch (e) {
      error = (e as Error).message;
    }
  }
  /** The page before the oldest shown, put in front without moving what the owner is reading. */
  async function loadOlder() {
    if (!older || loadingOlder) return;
    loadingOlder = true;
    const want = id;
    const h = scroller?.scrollHeight ?? 0;
    try {
      const p = await api.deskThread(want, older);
      if (want !== id) return;
      shown = [...(p.messages as StreamPost[]), ...shown];
      older = p.before;
      if (page) page = { ...page, refs: { ...p.refs, ...page.refs } };
      await tick();
      if (scroller) scroller.scrollTop += scroller.scrollHeight - h;
    } catch (e) {
      error = (e as Error).message;
    } finally {
      loadingOlder = false;
    }
  }
  function atBottom() {
    return !scroller || scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 40;
  }
  $effect(() => {
    void id;
    page = null;
    shown = [];
    older = undefined;
    replyTo = null;
    void load(true);
  });
  const later = throttle(() => void load(false), 400);
  $effect(() => {
    const e = live.lastEvent;
    if (e?.type.startsWith('msg.')) later();
  });

  async function send(d: Draft, files: Uploaded[]): Promise<string | null> {
    const refs = files.map((f) => ({ name: f.name, sha256: f.sha256, ext: f.ext }));
    const work = /\b([A-Z][A-Z0-9]{0,9}-\d+)\b/.exec(d.text)?.[1];
    const known = work && items.some((i) => i.id === work) ? work : undefined;
    const sent = replyTo
      ? await api.roomPost({ text: d.text, reply_to: replyTo, files: refs, work: known })
      : await api.roomPost({ to: d.to ?? (everyone ? 'all' : (page?.desk ?? id)), text: d.text, kind: d.kind === 'request' ? 'request' : undefined, by: d.by, files: refs, work: known });
    replyTo = null;
    await load(true);
    if (sent.note) return sent.note;
    return sent.recipients.length ? null : `${sent.id} waits: ${page?.label ?? 'the session'} isn't running; it gets it when it starts.`;
  }
  export function focus() {
    composer?.focus();
  }
</script>

<div class="desk-view" data-desk={id}>
  <div class="stream desk-stream" bind:this={scroller} onscroll={() => scroller && scroller.scrollTop < 60 && void loadOlder()}>
    <div class="fill" aria-hidden="true"></div>
    {#if error}
      <p class="err" role="alert">{error} <button class="btn ghost small" onclick={() => load(true)}>Try again</button></p>
    {:else if !page}
      <div aria-hidden="true">{#each [0, 1, 2] as i (i)}<div class="skel"></div>{/each}</div>
    {:else}
      {#if older}<button class="btn ghost small older" onclick={loadOlder} disabled={loadingOlder} data-older>{loadingOlder ? 'Loading…' : 'Older messages'}</button>{/if}
      {#if !page.live && !everyone}<p class="gone" role="note">{page.label} isn't running now. What you write waits for it and reaches it when it starts again.</p>{/if}
      {#each posts as p, i (p.id)}
        {#if !sameDay(posts[i - 1], p)}<Divider at={p.at} />{/if}
        {#if p.id === firstNew && i > 0}<Divider unread />{/if}
        <Post
          m={p}
          refs={page.refs}
          head={!continues(posts[i - 1], p) || p.id === firstNew || !!p.reply_to}
          showTo={false}
          replyOf={p.reply_to ? byId.get(p.reply_to) : undefined}
          onreply={isOwner(p) ? undefined : () => ((replyTo = p.id), composer?.focus())}
        />
      {:else}
        <div class="empty">
          <strong>{everyone ? 'Talk to every session at once' : `A private line to ${page.label}`}</strong>
          <p>{everyone ? 'What you write here reaches every running session as your words.' : `Only ${page.label} reads this. It reaches the session as your words, and its answers come back here.`} Paste or drop a screenshot to send it as a file.</p>
        </div>
      {/each}
    {/if}
  </div>
  <div class="dock">
    {#if replyTo}<p class="replying">Replying to {replyTo} <button class="btn ghost small" onclick={() => (replyTo = null)}>Cancel</button></p>{/if}
    <Composer bind:this={composer} id="room-text" label="Write on your desk as the owner" placeholder={everyone ? 'Write to every session' : `Write to ${page?.label ?? 'the session'}`} {members} {items} commands={false} {target} onsend={send} />
  </div>
</div>

<style>
  .desk-view {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-height: 0;
    min-width: 0;
  }
  /* Like any chat, a short thread sits on the composer, not at the top of the pane. */
  .stream {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: var(--s2) 0 var(--s3);
  }
  .fill {
    flex: 1 0 0;
  }
  .older {
    display: block;
    align-self: center;
    margin: var(--s1) auto var(--s2);
  }
  .gone {
    margin: var(--s2) var(--s4);
    padding: var(--s2) var(--s3);
    border-radius: var(--radius-sm);
    background: var(--amber-soft);
    color: var(--amber-ink);
    font-size: var(--text-sm);
  }
  .empty {
    display: grid;
    gap: 4px;
    margin: var(--s6) auto;
    max-width: 46ch;
    padding: 0 var(--s4);
    text-align: center;
    color: var(--text-2);
    font-size: var(--text-sm);
  }
  .empty p {
    margin: 0;
    color: var(--text-3);
  }
  .err {
    margin: var(--s3) var(--s4);
    color: var(--red-ink);
    font-size: var(--text-sm);
  }
  .skel {
    height: 44px;
    margin: var(--s2) var(--s4);
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
  }
  .dock {
    padding: var(--s2) var(--s4) var(--s3);
  }
  .replying {
    display: flex;
    align-items: center;
    gap: var(--s2);
    margin: 0 0 4px;
    color: var(--text-2);
    font-size: var(--text-xs);
  }
  @media (max-width: 760px) {
    .dock {
      padding-left: var(--s3);
      padding-right: var(--s3);
    }
  }
</style>
