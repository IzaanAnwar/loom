<script lang="ts" module>
  import type { TaskView } from '../../lib/types';
  import { api } from '../../lib/api';

  // A task's body and files never change once asked, so each is fetched once per page load.
  const cache: Record<string, Promise<TaskView>> = {};
  function load(id: string): Promise<TaskView> {
    if (!cache[id]) {
      cache[id] = api.task(id);
      cache[id].catch(() => delete cache[id]);
    }
    return cache[id];
  }
</script>

<script lang="ts">
  import { copyText } from '../../lib/copy';

  let { id, ask }: { id: string; ask: string } = $props();

  let view = $state<TaskView | null>(null);
  let failed = $state(false);
  let copied = $state<string | null>(null);
  let timer: ReturnType<typeof setTimeout> | undefined;

  $effect(() => {
    const mine = id;
    view = null;
    failed = false;
    load(mine).then(
      (v) => {
        if (mine === id) view = v;
      },
      () => {
        if (mine === id) failed = true;
      },
    );
  });

  async function copy(key: string, text: string, label: string) {
    await copyText(text, label);
    copied = key;
    clearTimeout(timer);
    timer = setTimeout(() => (copied = null), 2000);
  }
</script>

<section class="task" data-task={id} aria-label="Text for {id}">
  <div class="bar">
    <span class="label">Text to send</span>
    <span class="spacer"></span>
    <button class="btn small" type="button" data-copy="body" onclick={() => copy('body', view?.text ?? ask, `the text of ${id}`)}>
      {copied === 'body' ? 'Copied' : 'Copy'}
    </button>
  </div>
  {#if view}
    <!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitised by the server (pulldown-cmark + ammonia) -->
    <div class="md body">{@html view.html}</div>
  {:else}
    <p class="body raw">{ask}</p>
    {#if failed}<p class="muted small">Couldn't render this text; it is shown as written.</p>{/if}
  {/if}

  {#each view?.files ?? [] as f (f.id)}
    <figure class="file" data-file={f.id}>
      <figcaption class="bar">
        <a class="mono name" href="/api/artefacts/{f.id}/file" target="_blank" rel="noopener">{f.name}</a>
        {#if f.withheld}<span class="muted small">{f.withheld} line{f.withheld === 1 ? '' : 's'} withheld</span>{/if}
        <span class="spacer"></span>
        {#if f.text}
          <button class="btn small" type="button" data-copy={f.id} onclick={() => copy(f.id, f.text ?? '', f.name)}>
            {copied === f.id ? 'Copied' : 'Copy'}
          </button>
        {/if}
      </figcaption>
      {#if f.mime.startsWith('image/')}
        <img src="/api/artefacts/{f.id}/file" alt={f.note ?? f.name} loading="lazy" />
      {:else if f.html !== undefined}
        <!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitised by the server (pulldown-cmark + ammonia) -->
        <div class="md body">{@html f.html}</div>
      {:else}
        <p class="muted small">Too long to show here. <a href="/api/artefacts/{f.id}/file" download={f.name}>Download {f.name}</a></p>
      {/if}
    </figure>
  {/each}
  <span class="sr-only" aria-live="polite">{copied ? 'Copied' : ''}</span>
</section>

<style>
  .task {
    display: grid;
    gap: 6px;
    margin-top: 2px;
    max-width: 76ch;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .label {
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--muted);
  }
  .spacer {
    flex: 1;
  }
  .body {
    padding: 8px 10px;
    border: 1px solid var(--divider);
    border-radius: var(--radius);
    background: var(--surface-sunken);
    font-size: var(--text-sm);
  }
  .raw {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .file {
    display: grid;
    gap: 4px;
    margin: 0;
  }
  .name {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--text-xs);
  }
  .small {
    margin: 0;
    font-size: var(--text-xs);
  }
  img {
    max-width: 100%;
    border: 1px solid var(--divider);
    border-radius: var(--radius);
  }
</style>
