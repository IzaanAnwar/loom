<script lang="ts">
  import type { Card, CardStory } from '../../../lib/hub-types';
  import Icon from '../../../lib/icons/Icon.svelte';
  import { hub, hubApi, jiraUrl } from '../hub.svelte';

  /** A card's Jira story, which is optional: its key (opening on the Jira site), linked, changed or unlinked by
   *  hand (a key of the hub's Jira project or one it allows), or one asked of the hub's Jira sync. The story's
   *  description carries a fenced hub section naming the card and its link back; the rest of it is people's. */
  let { card }: { card: Card } = $props();

  let editing = $state(false);
  let key = $state('');
  let busy = $state(false);
  let error = $state<string | null>(null);
  const project = $derived(hub.board?.jira_project ?? null);
  const url = $derived(card.jira_key ? jiraUrl(card.jira_key, hub.board?.jira_site) : undefined);

  async function run(w: () => Promise<Card | CardStory>) {
    busy = true;
    error = await hub.write(w);
    busy = false;
    return !error;
  }

  function start() {
    key = card.jira_key ?? (project ? `${project}-` : '');
    error = null;
    editing = true;
  }

  async function unlink() {
    if (!confirm(`Unlink ${card.jira_key} from ${card.id}? The Jira story stays in Jira; you can link it again.`)) return;
    await run(() => hubApi.edit(card.id, { jira_key: null }));
  }

  async function save(e: SubmitEvent) {
    e.preventDefault();
    const k = key.trim().toUpperCase();
    if (await run(() => hubApi.edit(card.id, { jira_key: k || null }))) editing = false;
  }
</script>

<div class="jira">
  {#if editing}
    <form class="key" onsubmit={save}>
      <!-- svelte-ignore a11y_autofocus -->
      <input class="input slim mono" bind:value={key} maxlength="40" placeholder="ABC-12" aria-label="Jira key" autofocus
        onkeydown={(e) => e.key === 'Escape' && (e.preventDefault(), (editing = false))} />
      <button class="btn primary small" disabled={busy}>Link</button>
      <button type="button" class="btn ghost small" onclick={() => (editing = false)}>Cancel</button>
    </form>
  {:else if card.jira_key}
    {#if url}<a class="mono keylink" href={url} target="_blank" rel="noreferrer">{card.jira_key}<Icon name="external" size={11} /></a>{:else}<span class="mono">{card.jira_key}</span>{/if}
    {#if card.jira_status}<span class="chip">{card.jira_status}</span>{/if}
    <span class="acts">
      <button class="btn ghost small" onclick={start} disabled={busy} aria-label="Change the Jira key">Change</button>
      <button class="btn ghost small" onclick={unlink} disabled={busy} aria-label="Unlink the Jira story">Unlink</button>
    </span>
  {:else if card.jira_wanted}
    <span class="chip active" title="The hub's Jira sync makes it on its next turn">Story requested</span>
    <span class="acts"><button class="btn ghost small" onclick={() => run(() => hubApi.edit(card.id, { jira_story: false }))} disabled={busy}>Cancel request</button></span>
  {:else}
    <span class="faint">Not linked</span>
    <span class="acts">
      <button class="btn ghost small" onclick={start}><Icon name="link" size={12} />Link Jira key</button>
      {#if project}<button class="btn ghost small" onclick={() => run(() => hubApi.edit(card.id, { jira_story: true }))} disabled={busy}><Icon name="plus" size={12} />Create Jira story</button>{/if}
    </span>
  {/if}
</div>
{#if error}<p class="error" role="alert">{error}</p>{/if}

<style>
  .jira,
  .key {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }
  .keylink {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    color: var(--accent-ink);
    text-decoration: none;
  }
  .keylink:hover {
    text-decoration: underline;
  }
  .acts {
    display: inline-flex;
    gap: var(--s3);
    margin-left: auto;
  }
  .acts .btn {
    color: var(--text-3);
  }
  .acts .btn:hover {
    color: var(--text);
  }
  .slim {
    width: 120px;
    min-height: 24px;
    padding: 0 6px;
    font-size: var(--text-sm);
  }
  .error {
    grid-column: 2;
    margin: 0;
    color: var(--red-ink);
    font-size: var(--text-xs);
  }
</style>
