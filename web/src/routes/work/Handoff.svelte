<script lang="ts">
  import { tick } from 'svelte';
  import { api } from '../../lib/api';
  import { clock } from '../../lib/clock.svelte';
  import { ago } from '../../lib/format';
  import { live } from '../../lib/live.svelte';
  import type { WorkView } from '../../lib/types';
  import Icon from '../../lib/icons/Icon.svelte';
  import MarkdownField from '../board/MarkdownField.svelte';

  /** The note agents keep current on the item: where it stands, the next step, how to resume. Pinned on top. */
  let { view }: { view: WorkView } = $props();

  const id = $derived(view.work.id);
  const h = $derived(view.handoff ?? null);
  let editing = $state(false);
  let text = $state('');
  let busy = $state(false);
  let open = $state(false);
  const long = $derived((h?.body_md.length ?? 0) > 600);

  async function edit() {
    text = h?.body_md ?? '';
    editing = true;
    await tick();
    document.getElementById(`handoff-${id}`)?.focus();
  }
  async function save() {
    busy = true;
    const ok = await live.act(() => api.setHandoff(id, text), id);
    busy = false;
    if (ok) editing = false;
  }
</script>

<section class="handoff" aria-label="Handoff" data-handoff={id}>
  <header>
    <Icon name="flag" size={13} />
    <h3>Handoff</h3>
    {#if h}
      <span class="meta">v{h.version} · {h.updated_by} · {ago(h.updated_at, clock.now)}</span>
    {/if}
    <span class="grow"></span>
    {#if !editing}
      <button class="btn ghost small" onclick={edit}>{h ? 'Edit' : 'Write one'}</button>
    {/if}
  </header>
  {#if editing}
    <MarkdownField bind:value={text} label="Handoff note" id="handoff-{id}" rows={8} onsubmit={save}
      placeholder="Where it stands, the next step, gotchas, branch and worktree, the commands to resume." />
    <div class="row-end">
      <button class="btn ghost small" onclick={() => (editing = false)}>Cancel</button>
      <button class="btn primary small" onclick={save} disabled={busy} title="⌘ Enter">Save</button>
    </div>
  {:else if h && view.html.handoff}
    <div class="note" class:clipped={long && !open}>
      <!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitised by the server (pulldown-cmark + ammonia) -->
      <div class="md">{@html view.html.handoff}</div>
    </div>
    {#if long}
      <button class="btn ghost small more" onclick={() => (open = !open)}>{open ? 'Show less' : 'Show the whole note'}</button>
    {/if}
  {:else}
    <p class="empty">No handoff yet. Agents keep one with <code>loom work handoff {id} --set -</code>.</p>
  {/if}
</section>

<style>
  .handoff {
    display: grid;
    gap: var(--s2);
    margin: var(--s2) 0 var(--s3);
    padding: var(--s2) var(--s3) var(--s3);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
  }
  header {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 28px;
    color: var(--text-2);
  }
  h3 {
    margin: 0;
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text);
  }
  .meta {
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .grow {
    flex: 1;
  }
  .note {
    position: relative;
  }
  .note.clipped {
    max-height: 168px;
    overflow: hidden;
  }
  .note .md :global(p:first-child) {
    margin-top: 0;
  }
  .note .md :global(p:last-child) {
    margin-bottom: 0;
  }
  .more {
    justify-self: start;
  }
  .row-end {
    display: flex;
    justify-content: flex-end;
    gap: var(--s2);
  }
  .empty {
    margin: 0;
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  code {
    font-family: var(--mono);
    font-size: var(--text-xs);
  }
</style>
