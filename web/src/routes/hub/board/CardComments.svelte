<script lang="ts">
  import type { Card, CardComment, CardStory } from '../../../lib/hub-types';
  import Markdown from '../../../lib/Markdown.svelte';
  import Avatar from '../../../lib/icons/Avatar.svelte';
  import { ago } from '../../../lib/format';
  import MarkdownField from '../../board/MarkdownField.svelte';
  import { dayTime, hub, hubApi } from '../hub.svelte';

  /** The card's thread: who said what and when, oldest first; its author edits or deletes their own. `comments`
   *  come with the card's story, read when the panel opens (null until then). */
  let { card, comments }: { card: Card; comments: CardComment[] | null } = $props();

  const now = Date.now();
  let draft = $state('');
  let editing = $state<string | null>(null);
  let edit = $state('');
  let busy = $state(false);
  let error = $state<string | null>(null);

  async function run(w: () => Promise<CardStory>) {
    busy = true;
    error = await hub.write(w);
    busy = false;
    return !error;
  }

  /** An empty comment isn't sent: the box takes focus and says so. */
  let empty = $state(false);
  async function send() {
    if (busy) return;
    if (!draft.trim()) {
      empty = true;
      document.getElementById(`cm-new-${card.id}`)?.focus();
      return;
    }
    empty = false;
    if (await run(() => hubApi.comment(card.id, draft))) draft = '';
  }
  $effect(() => {
    if (draft.trim()) empty = false;
  });

  function startEdit(c: CardComment) {
    editing = c.id;
    edit = c.body;
  }

  async function saveEdit(c: CardComment) {
    if (await run(() => hubApi.editComment(card.id, c.id, edit))) editing = null;
  }

  async function remove(c: CardComment) {
    if (!confirm('Delete this comment? It cannot be brought back.')) return;
    await run(() => hubApi.deleteComment(card.id, c.id));
  }
</script>

<section class="comments" aria-labelledby="cm-{card.id}">
  <h3 class="section-title" id="cm-{card.id}">Comments {#if card.comment_count}<span class="count">{card.comment_count}</span>{/if}</h3>
  {#if comments === null}
    {#if card.comment_count}<p class="faint">Loading comments…</p>{:else}<p class="faint">No comments yet. Questions and decisions about this card go here.</p>{/if}
  {:else if comments.length}
    <ol class="thread">
      {#each comments as c (c.id)}
        <li data-comment={c.id}>
          <Avatar who={c.by} label={hub.name(c.by)} size={20} />
          <div class="cbody">
            <div class="meta">
              <b>{hub.name(c.by)}</b>
              <span class="faint" title={dayTime(c.at)}>{ago(c.at, now)}{c.edited_at ? ' · edited' : ''}</span>
              {#if c.by === hub.me?.id && editing !== c.id}
                <span class="own">
                  <button class="link" onclick={() => startEdit(c)}>Edit</button>
                  <span class="sep" aria-hidden="true"></span>
                  <button class="link danger" onclick={() => remove(c)}>Delete</button>
                </span>
              {/if}
            </div>
            {#if editing === c.id}
              <MarkdownField id="cm-edit-{c.id}" label="Edit comment" bind:value={edit} rows={3} onsubmit={() => saveEdit(c)} sans />
              <div class="row">
                <button class="btn primary small" onclick={() => saveEdit(c)} disabled={busy || !edit.trim()}>Save</button>
                <button class="btn ghost small" onclick={() => (editing = null)}>Cancel</button>
              </div>
            {:else}
              <div class="text"><Markdown text={c.body} /></div>
            {/if}
          </div>
        </li>
      {/each}
    </ol>
  {:else}
    <p class="faint">No comments yet. Questions and decisions about this card go here.</p>
  {/if}
  <div class="new">
    <MarkdownField id="cm-new-{card.id}" label="New comment" bind:value={draft} rows={3} placeholder="Write a comment" onsubmit={send} sans />
    {#if empty}<p class="error" role="alert">Write a comment first</p>{/if}
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <div class="row">
      <button class="btn primary small" onclick={send} disabled={busy}>{busy ? 'Sending…' : 'Comment'}</button>
      <span class="faint hint"><kbd>⌘</kbd> <kbd>Enter</kbd> sends</span>
    </div>
  </div>
</section>

<style>
  .comments {
    display: grid;
    gap: var(--s2);
  }
  .thread {
    display: grid;
    gap: var(--s3);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .thread li {
    display: grid;
    grid-template-columns: 20px minmax(0, 1fr);
    gap: var(--s2);
  }
  .cbody {
    display: grid;
    gap: 2px;
    min-width: 0;
  }
  .meta {
    display: flex;
    align-items: baseline;
    gap: var(--s2);
    font-size: var(--text-sm);
  }
  .meta b {
    font-weight: 600;
  }
  /* Edit and Delete kept apart by a hairline and space, so a slip never deletes. */
  .own {
    display: inline-flex;
    align-items: center;
    gap: var(--s3);
    margin-left: auto;
  }
  .sep {
    width: 1px;
    height: 12px;
    background: var(--line-strong);
  }
  .link.danger:hover {
    color: var(--red-ink);
  }
  .link {
    all: unset;
    color: var(--text-3);
    font-size: var(--text-xs);
    cursor: pointer;
  }
  .link:hover {
    color: var(--text);
    text-decoration: underline;
  }
  .link:focus-visible {
    outline: 2px solid var(--accent);
  }
  .text {
    font-size: var(--text-sm);
  }
  .new {
    display: grid;
    gap: var(--s2);
    padding-top: var(--s2);
  }
  .row {
    display: flex;
    align-items: center;
    gap: var(--s2);
  }
  .hint {
    margin-left: auto;
    font-size: var(--text-xs);
  }
  .error {
    margin: 0;
    color: var(--red-ink);
    font-size: var(--text-sm);
  }
</style>
