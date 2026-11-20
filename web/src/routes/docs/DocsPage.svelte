<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import { clock } from '../../lib/clock.svelte';
  import { agoText } from '../../lib/format';
  import Icon from '../../lib/icons/Icon.svelte';
  import { live } from '../../lib/live.svelte';
  import { docPath, link, navigate, workPath } from '../../lib/router.svelte';
  import type { DocsRecent } from '../../lib/types';
  import PageHeader from '../../shell/PageHeader.svelte';

  /** The documents agents opened for the owner (`loom doc open`), newest first, and a box to open any path. */
  let view = $state<DocsRecent | null>(null);
  let error = $state<string | null>(null);
  let path = $state('');

  async function load() {
    try {
      view = await api.docsRecent();
      error = null;
    } catch (e) {
      error = (e as Error).message;
    }
  }
  onMount(() => {
    void live.start();
    void load();
  });
  $effect(() => {
    if (live.lastEvent?.type === 'doc.opened') void load();
  });

  const name = (p: string) => p.split('/').pop() ?? p;
  const dir = (p: string) => p.slice(0, p.lastIndexOf('/')) || '/';
  const by = (actor: string) => (actor.startsWith('agent:') ? actor.slice('agent:'.length) : actor);
  function open(e: SubmitEvent) {
    e.preventDefault();
    const p = path.trim();
    if (p) navigate(docPath(p));
  }
</script>

<main class="page" data-page="docs">
  <PageHeader title="Docs" icon="doc" sub="documents agents opened for you" />
  <div class="body">
    <form class="open" onsubmit={open}>
      <label class="sr-only" for="doc-path">Open a file path</label>
      <input id="doc-path" class="input mono" placeholder="/absolute/path/to/a/doc.md" bind:value={path} autocomplete="off" spellcheck="false" />
      <button class="btn" type="submit" disabled={!path.trim()}>Open</button>
    </form>

    {#if error}
      <p class="err" role="alert">Could not read the docs: {error}</p>
    {:else if !view}
      <div aria-busy="true"><span class="skeleton"></span></div>
    {:else if !view.docs.length}
      <div class="empty">
        <p>No documents yet. An agent opens one for you with <code>loom doc open &lt;path&gt;</code>.</p>
        {#if view.roots.length}<p class="faint">The reader serves files under {view.roots.join(', ')}.</p>{/if}
      </div>
    {:else}
      <ul class="list" aria-label="Recently opened documents">
        {#each view.docs as d (d.path)}
          <li>
            <a class="row" href={docPath(d.path)} onclick={link} data-doc={d.path}>
              <Icon name="doc" size={15} />
              <span class="name">{name(d.path)}</span>
              <span class="dir mono" title={d.path}>{dir(d.path)}</span>
              <span class="when faint">{by(d.by)}, {agoText(d.opened_at, clock.now)}</span>
            </a>
            {#if d.work_id}<a class="work mono" href={workPath(d.work_id)} onclick={link}>{d.work_id}</a>{/if}
          </li>
        {/each}
      </ul>
    {/if}
  </div>
</main>

<style>
  .body {
    max-width: 960px;
    padding: var(--s5);
    display: grid;
    gap: var(--s4);
  }
  .open {
    display: flex;
    gap: var(--s2);
  }
  .open .input {
    flex: 1;
    min-width: 0;
  }
  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--s2);
    padding-right: var(--s3);
  }
  li + li {
    border-top: 1px solid var(--line);
  }
  .row {
    flex: 1;
    min-width: 0;
    display: grid;
    grid-template-columns: 16px minmax(0, max-content) minmax(0, 1fr) auto;
    align-items: center;
    gap: var(--s3);
    min-height: var(--row);
    padding: 0 var(--s3);
    color: var(--text);
  }
  .row:hover {
    text-decoration: none;
    background: var(--surface-hover);
  }
  .row :global(.icon) {
    color: var(--text-3);
  }
  .name {
    font-weight: 500;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .dir {
    color: var(--text-3);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .when {
    font-size: var(--text-sm);
    white-space: nowrap;
  }
  .work {
    flex: none;
  }
  .empty {
    color: var(--text-2);
  }
  .err {
    color: var(--red-ink);
  }
  @media (max-width: 600px) {
    .row {
      grid-template-columns: 16px minmax(0, 1fr);
      padding: var(--s2) var(--s3);
    }
    .dir,
    .when {
      grid-column: 2;
    }
  }
</style>
