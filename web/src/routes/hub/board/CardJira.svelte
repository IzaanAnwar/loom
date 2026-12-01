<script lang="ts">
  import type { Card, CardStory } from '../../../lib/hub-types';
  import Icon from '../../../lib/icons/Icon.svelte';
  import { hub, hubApi, jiraUrl } from '../hub.svelte';

  /** A card's Jira story, which is optional: its key (opening on the Jira site), linked, changed or unlinked by
   *  hand (a key of the hub's Jira project or one it allows), or one asked of the hub's Jira sync. The story's
   *  description carries a fenced hub section naming the card and its link back; the rest of it is people's. */
  let { card }: { card: Card } = $props();

  let editing = $state(false);
  let menu = $state(false);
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
    menu = false;
    editing = true;
  }

  /** Unlinking keeps the story in Jira; Undo links it again. */
  async function unlink() {
    menu = false;
    const id = card.id;
    const was = card.jira_key;
    if (!was || !(await run(() => hubApi.edit(id, { jira_key: null, expect_jira_key: was })))) return;
    // Undo only while the card still has no story and no ask: the server refuses it if either changed meanwhile.
    hub.notify(`Unlinked ${was} from ${id}. The story stays in Jira.`, () =>
      hub.write(() => hubApi.edit(id, { jira_key: was, expect_jira_key: null })),
    );
  }

  function closeMenu(e: FocusEvent) {
    if (!(e.currentTarget as HTMLElement).contains(e.relatedTarget as Node | null)) menu = false;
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
    <Icon name="ticket" size={14} />
    {#if url}<a class="keylink" href={url} target="_blank" rel="noreferrer">{card.jira_key}<Icon name="external" size={11} /></a>{:else}<span>{card.jira_key}</span>{/if}
    <!-- Jira's own words for the status, as Jira writes them. -->
    {#if card.jira_status}<span class="chip">{card.jira_status}</span>{/if}
    <span class="menu" onfocusout={closeMenu}>
      <button class="btn ghost small icon dots" onclick={() => (menu = !menu)} disabled={busy} aria-haspopup="menu" aria-expanded={menu}
        aria-label="Jira story actions" title="Change or unlink"
        ><svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><circle cx="3.5" cy="8" r="1.4" /><circle cx="8" cy="8" r="1.4" /><circle cx="12.5" cy="8" r="1.4" /></svg></button
      >
      {#if menu}
        <span class="pop" role="menu" tabindex="-1" onkeydown={(e) => e.key === 'Escape' && (e.stopPropagation(), e.preventDefault(), (menu = false))}>
          <button role="menuitem" onclick={start}><Icon name="edit" size={13} />Change key</button>
          <button role="menuitem" onclick={unlink}><Icon name="close" size={13} />Unlink</button>
        </span>
      {/if}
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
  .menu {
    position: relative;
    margin-left: auto;
  }
  /* A visible 28px ghost button (dots in the secondary text colour, a hairline at rest) in a 40px hit area. */
  .menu .dots {
    position: relative;
    width: 28px;
    height: 28px;
    border-color: var(--line-strong);
    color: var(--text-2);
  }
  .menu .dots:hover {
    color: var(--text);
  }
  .menu .dots::before {
    content: '';
    position: absolute;
    inset: -6px;
  }
  .dots svg {
    fill: currentColor;
  }
  .pop {
    position: absolute;
    top: calc(100% + 4px);
    right: 0;
    z-index: 5;
    display: grid;
    min-width: 160px;
    padding: 4px;
    border-radius: var(--radius);
    background: var(--surface-raised);
    box-shadow: var(--shadow-overlay);
    transform-origin: top right;
    animation: pop 120ms cubic-bezier(0.23, 1, 0.32, 1);
  }
  @keyframes pop {
    from {
      opacity: 0;
      transform: scale(0.95);
    }
  }
  .pop button {
    all: unset;
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 32px;
    padding: 0 var(--s2);
    border-radius: var(--radius-sm);
    color: var(--text);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .pop button:hover,
  .pop button:focus-visible {
    background: var(--surface-hover);
  }
  .pop button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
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
