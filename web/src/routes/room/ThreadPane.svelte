<script lang="ts">
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import type { MessageView, RoomRef, Uploaded } from '../../lib/types';
  import Icon from '../../lib/icons/Icon.svelte';
  import Composer from './Composer.svelte';
  import Post from './Post.svelte';
  import type { Draft } from './room';

  let {
    id,
    refs,
    members,
    items,
    onclose,
  }: { id: string; refs: Record<string, RoomRef>; members: string[]; items: { id: string; title: string }[]; onclose: () => void } = $props();

  let view = $state<MessageView | null>(null);
  let error = $state<string | null>(null);
  let composer: Composer | undefined = $state();

  async function load() {
    try {
      view = await api.roomMessage(id);
      error = null;
    } catch (e) {
      error = (e as Error).message;
    }
  }
  $effect(() => {
    void id;
    view = null;
    void load();
  });
  $effect(() => {
    const e = live.lastEvent;
    if (e?.type === 'msg.sent' && (e.data as { reply_to?: string } | undefined)?.reply_to === id) void load();
  });

  async function send(d: Draft, files: Uploaded[]): Promise<string | null> {
    const refs = files.map((f) => ({ name: f.name, sha256: f.sha256, ext: f.ext }));
    const sent = await api.roomPost({ text: d.text, reply_to: id, files: refs });
    await load();
    return `Replied (${sent.id}).`;
  }
  export function focus() {
    composer?.focus();
  }
  const seen = $derived((view?.receipts ?? []).filter((r) => r.seen_at).map((r) => r.to));
</script>

<section class="thread-pane" aria-label="Thread {id}" data-thread-pane={id}>
  <header>
    <h3>Thread</h3>
    <button class="btn ghost icon small" onclick={onclose} aria-label="Close the thread" title="Close (Esc)"><Icon name="close" size={13} /></button>
  </header>
  <div class="scroll">
    {#if error}<p class="err" role="alert">{error}</p>{/if}
    {#if !view}
      <div class="skel" aria-hidden="true"></div>
    {:else}
      <Post m={view.message} {refs} />
      {#if view.receipts.length}
        <p class="receipts">{seen.length ? `Seen by ${seen.join(', ')}` : `Delivered to ${view.receipts.map((r) => r.to).join(', ')}, not seen yet`}</p>
      {/if}
      <p class="count">{view.replies.length ? `${view.replies.length} ${view.replies.length === 1 ? 'reply' : 'replies'}` : 'No replies yet'}</p>
      {#each view.replies as r (r.id)}<Post m={r} {refs} />{/each}
    {/if}
  </div>
  <div class="dock">
    <Composer bind:this={composer} id="thread-text" label="Reply in the thread" placeholder="Reply as the owner" {members} {items} commands={false} onsend={send} />
  </div>
</section>

<style>
  .thread-pane {
    display: flex;
    flex-direction: column;
    min-height: 0;
    height: 100%;
    min-width: 0;
    background: var(--surface-app);
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: var(--s2) var(--s3);
    border-bottom: 1px solid var(--line);
  }
  h3 {
    margin: 0;
    font-size: var(--text-sm);
  }
  .scroll {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: var(--s2) 0;
  }
  .receipts,
  .count {
    margin: var(--s1) var(--s4);
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .count {
    padding-top: var(--s2);
    border-top: 1px solid var(--line);
  }
  .dock {
    padding: var(--s2) var(--s3) var(--s3);
  }
  .err {
    margin: var(--s2) var(--s4);
    color: var(--red-ink);
    font-size: var(--text-sm);
  }
  .skel {
    height: 80px;
    margin: var(--s2) var(--s4);
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
  }
</style>
