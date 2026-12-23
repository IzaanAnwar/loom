<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { ui } from '../../lib/ui.svelte';
  import { clock } from '../../lib/clock.svelte';
  import { ago, clockTime, describe } from '../../lib/format';
  import {
    PRIORITIES,
    RISKS,
    WORK_TYPES,
    type Priority,
    type Risk,
    type WorkEdit,
    type WorkType,
    type WorkView,
  } from '../../lib/types';
  import MarkdownField from './MarkdownField.svelte';

  let {
    editId,
    startIn = 'todo',
    onclose,
  }: { editId: string | null; startIn?: 'backlog' | 'todo'; onclose: () => void } = $props();

  let dialog: HTMLDialogElement;
  let busy = $state(false);
  let loaded = $state(false);
  let comment = $state('');

  const form = $state({
    title: '',
    body_md: '',
    type: 'feature' as WorkType,
    repo: '',
    areas: '',
    priority: 'medium' as Priority,
    risk: 'low' as Risk,
    parent_id: '',
    accountable_id: '',
    state: untrack(() => startIn),
    blocked_by: '',
    domains: '',
    proofs: '',
  });
  let initial = { ...form };

  const view = $derived(editId ? live.details.get(editId) : undefined);
  const list = (s: string) =>
    s
      .split(/[,\n]/)
      .map((x) => x.trim())
      .filter(Boolean);
  const lines = (s: string) =>
    s
      .split('\n')
      .map((x) => x.trim())
      .filter(Boolean);

  /** The item's version: the seq of its latest create or edit event. */
  const version = (v: WorkView) =>
    Math.max(0, ...v.events.filter((e) => e.type === 'work.created' || e.type === 'work.edited').map((e) => e.seq));

  let opened = $state(0);
  const latest = $derived(view ? version(view) : 0);
  const stale = $derived(!!editId && loaded && latest > opened);
  const changedBy = $derived(view?.events.find((e) => e.seq === latest)?.actor_id ?? 'someone');

  function fill(v: WorkView) {
    const w = v.work;
    Object.assign(form, {
      title: w.title,
      body_md: w.body_md ?? '',
      type: w.type,
      repo: w.repo ?? '',
      areas: w.areas.join(', '),
      priority: w.priority,
      risk: w.risk,
      parent_id: w.parent_id ?? '',
      accountable_id: w.accountable_id ?? '',
      blocked_by: v.blocked_by.map((b) => b.id).join(', '),
      domains: v.domains.join(', '),
      proofs: '',
    });
    initial = { ...form };
    opened = version(v);
    loaded = true;
  }

  /** A fresh copy, never the cached detail of an expanded card. */
  async function fresh(id: string): Promise<WorkView | undefined> {
    await live.loadDetail(id);
    return live.details.get(id);
  }

  let done = false;

  /** Once per instance: a close event queued by this dialog must not close the next drawer. */
  function finish() {
    if (done) return;
    done = true;
    onclose();
  }

  function close() {
    dialog.close();
    finish();
  }

  onMount(() => {
    dialog.showModal();
    if (editId) {
      live.drawerId = editId;
      void fresh(editId).then((v) => (v ? fill(v) : close()));
    } else {
      loaded = true;
      dialog.querySelector<HTMLInputElement>('input[name="title"]')?.focus();
    }
    return () => (live.drawerId = null);
  });

  function edits(): WorkEdit {
    const e: WorkEdit = {};
    const changed = (k: keyof typeof form) => form[k] !== initial[k];
    if (changed('title')) e.title = form.title.trim();
    if (changed('body_md')) e.body_md = form.body_md;
    if (changed('type')) e.type = form.type;
    if (changed('repo')) e.repo = form.repo.trim() || null;
    if (changed('areas')) e.areas = list(form.areas);
    if (changed('priority')) e.priority = form.priority;
    if (changed('risk')) e.risk = form.risk;
    if (changed('parent_id')) e.parent_id = form.parent_id.trim() || null;
    if (changed('accountable_id')) e.accountable_id = form.accountable_id.trim() || null;
    if (changed('blocked_by')) e.blocked_by = list(form.blocked_by);
    if (changed('domains')) e.domains = list(form.domains);
    if (lines(form.proofs).length) e.add_proofs = lines(form.proofs);
    return e;
  }

  async function save(ev: SubmitEvent) {
    ev.preventDefault();
    if (!form.title.trim()) return;
    busy = true;
    if (editId) {
      const now = await fresh(editId);
      if (now && version(now) > opened) {
        busy = false;
        live.toast(`Not saved: ${editId} changed since you opened it. Load theirs or keep yours, then save.`);
        return;
      }
      const e = edits();
      const ok = !Object.keys(e).length || (await live.act(() => api.edit(editId, e), editId));
      busy = false;
      if (ok) finish();
      return;
    }
    let created = '';
    const ok = await live.act(async () => {
      const res = await api.create({
        title: form.title.trim(),
        body_md: form.body_md,
        type: form.type,
        repo: form.repo.trim() || null,
        areas: list(form.areas),
        priority: form.priority,
        risk: form.risk,
        parent_id: form.parent_id.trim() || null,
        accountable_id: form.accountable_id.trim() || null,
        state: form.state,
        horizon: ui.create?.horizon ?? 'now',
        blocked_by: list(form.blocked_by),
        domains: list(form.domains),
        proofs: lines(form.proofs),
      });
      created = res.work.id;
      if (res.similar.length) {
        live.toast(`${created} created. Similar: ${res.similar.map((s) => `${s.id} ${s.title}`).join('; ')}`, 'info');
      }
    });
    busy = false;
    if (ok) {
      live.focusId = created;
      finish();
    }
  }

  async function sendComment() {
    const body = comment.trim();
    if (!editId || !body) return;
    busy = true;
    if (await live.act(() => api.comment(editId, body), editId)) comment = '';
    busy = false;
  }
</script>

<dialog bind:this={dialog} class="drawer" onclose={finish} oncancel={finish} aria-labelledby="drawer-h">
  <form class="body" onsubmit={save}>
    <header>
      <h2 id="drawer-h">{editId ? `Edit ${editId}` : 'New work'}</h2>
      <span class="spacer"></span>
      <button type="button" class="btn ghost small" onclick={close} aria-label="Close">Close</button>
    </header>

    {#if !loaded}
      <p class="muted">Loading…</p>
    {:else}
      {#if stale && view}
        <div class="notice" role="alert">
          <span>Changed since you opened it, by {changedBy}.</span>
          <button type="button" class="btn small" onclick={() => fill(view)}>Load theirs</button>
          <button type="button" class="btn ghost small" onclick={() => (opened = latest)}>Keep mine</button>
        </div>
      {/if}
      <label class="field">Title <input name="title" required bind:value={form.title} /></label>
      <div class="grid">
        <label class="field"
          >Type
          <select bind:value={form.type}>{#each WORK_TYPES as t (t)}<option value={t}>{t}</option>{/each}</select>
        </label>
        <label class="field"
          >Priority
          <select bind:value={form.priority}>{#each PRIORITIES as p (p)}<option value={p}>{p}</option>{/each}</select>
        </label>
        <label class="field"
          >Risk
          <select bind:value={form.risk}>{#each RISKS as r (r)}<option value={r}>{r}</option>{/each}</select>
        </label>
        {#if !editId}
          <label class="field"
            >Start in
            <select bind:value={form.state}><option value="todo">todo</option><option value="backlog">backlog</option></select>
          </label>
        {/if}
        <label class="field">Repo <input bind:value={form.repo} placeholder="repo name" /></label>
        <label class="field">Areas <input bind:value={form.areas} placeholder="ui, billing" /></label>
        <label class="field">Accountable <input bind:value={form.accountable_id} placeholder="person id" /></label>
        <label class="field">Parent <input bind:value={form.parent_id} placeholder="ITEM-130" /></label>
        <label class="field">Blocked by <input bind:value={form.blocked_by} placeholder="ITEM-129" /></label>
        <label class="field">Domains <input bind:value={form.domains} placeholder="billing" /></label>
      </div>
      <MarkdownField id="body-md" label="Body (markdown)" bind:value={form.body_md} rows={10} />
      {#if view?.proofs.length}
        <ol class="proofs muted">
          {#each view.proofs as p (p.n)}<li>{p.text}{p.evidence_id ? ' (proved)' : ''}</li>{/each}
        </ol>
      {/if}
      <label class="field"
        >{editId ? 'Add proofs' : 'Proofs'} (one per line)
        <textarea rows="2" bind:value={form.proofs}></textarea>
      </label>
      <div class="actions">
        <button class="btn primary" type="submit" disabled={busy || !form.title.trim()}>{editId ? 'Save' : 'Create'}</button>
        <button class="btn ghost" type="button" onclick={close}>Cancel</button>
      </div>
    {/if}
  </form>

  {#if editId && view}
    <section class="comments" aria-labelledby="comments-h">
      <h3 id="comments-h">Comments</h3>
      {#each view.comments as c (c.id)}
        <article class="comment" data-comment={c.id}>
          <div class="muted meta">{c.actor_id} · {ago(c.created_at, clock.now)}</div>
          <!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitised by the server (pulldown-cmark + ammonia) -->
          <div class="md">{@html view.html.comments[c.id] ?? ''}</div>
        </article>
      {:else}
        <p class="muted">No comments yet.</p>
      {/each}
      <MarkdownField id="comment-md" label="New comment" bind:value={comment} rows={3} onsubmit={sendComment} />
      <div class="actions">
        <button class="btn tonal small" type="button" disabled={busy || !comment.trim()} onclick={sendComment}>Comment</button>
        <span class="muted hint">⌘ Enter sends</span>
      </div>

      <h3>Recent events</h3>
      <ol class="events">
        {#each view.events.slice(-30).reverse() as e (e.seq)}
          <li><span class="mono muted">{clockTime(e.ts)}</span> {describe(e)}</li>
        {/each}
      </ol>
    </section>
  {/if}
</dialog>

<style>
  .drawer {
    margin: 0 0 0 auto;
    height: 100dvh;
    max-height: 100dvh;
    width: min(680px, 100vw);
    border: 0;
    border-left: 1px solid var(--border);
    padding: 0;
    background: var(--card);
    color: var(--fg);
    box-shadow: var(--overlay-shadow);
    overflow-y: auto;
    animation: slide-in 0.16s var(--ease);
  }
  @keyframes slide-in {
    from {
      opacity: 0;
      transform: translateX(16px);
    }
  }
  .drawer::backdrop {
    background: var(--scrim);
  }
  .body,
  .comments {
    display: grid;
    gap: 12px;
    padding: 16px;
  }
  .comments {
    border-top: 1px solid var(--divider);
  }
  header {
    display: flex;
    align-items: center;
  }
  h2 {
    margin: 0;
    font-size: 15px;
  }
  h3 {
    margin: 4px 0 0;
    font-size: var(--text-md);
  }
  .spacer {
    flex: 1;
  }
  .notice {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    padding: 8px 12px;
    border-radius: var(--radius);
    background: var(--warning-soft);
    color: var(--warning-ink);
    font-size: var(--text-md);
  }
  .notice span {
    flex: 1;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
    gap: 8px;
  }
  .actions {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .proofs {
    margin: 0;
    padding-left: 20px;
    font-size: var(--text-sm);
  }
  .comment {
    padding: 8px 12px;
    border: 1px solid var(--divider);
    border-radius: var(--radius);
  }
  .meta,
  .hint {
    font-size: var(--text-xs);
  }
  .events {
    list-style: none;
    margin: 0;
    padding: 0;
    font-size: var(--text-sm);
    display: grid;
    gap: 2px;
  }
</style>
