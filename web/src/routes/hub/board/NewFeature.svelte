<script lang="ts">
  import { onMount, tick } from 'svelte';
  import type { Card, Priority } from '../../../lib/hub-types';
  import Icon from '../../../lib/icons/Icon.svelte';
  import Avatar from '../../../lib/icons/Avatar.svelte';
  import { hub, hubApi } from '../hub.svelte';
  import ColumnIcon from './ColumnIcon.svelte';

  /** Create a feature and split it into modules, each assigned to a person; with `parent`, add modules to it. Each
   *  card lands on its assignee's laptop as an item. */
  let { parent = null, onclose }: { parent?: Card | null; onclose: () => void } = $props();

  interface Mod {
    key: number;
    title: string;
    assignee: string;
    repo: string;
  }
  let dialog: HTMLDialogElement;
  let busy = $state(false);
  let error = $state<string | null>(null);
  let next = 0;
  const form = $state({ title: '', description: '', priority: 'medium' as Priority, target_date: '', assignee: '', repo: '', jira_key: '', release_notes: '' });
  const blankMod = (): Mod => ({ key: next++, title: '', assignee: '', repo: parent?.repo ?? form.repo });
  let modules = $state<Mod[]>([]);
  /** LOOM-646: Jira is optional: a story for the feature, and one per module, only when asked. */
  const jiraProject = $derived(hub.board?.jira_project ?? null);
  let featureStory = $state(false);
  const named = $derived(modules.filter((m) => m.title.trim()).length);
  /** Jira is optional: nothing is ticked until someone asks for stories. */
  let moduleStories = $state(false);
  /** The main button says what it makes: "Add 1 module", "Add 2 modules and Jira stories". */
  const addLabel = $derived.by(() => {
    if (!named) return 'Add modules';
    const what = named === 1 ? 'Add 1 module' : `Add ${named} modules`;
    if (!jiraProject || !moduleStories) return what;
    return `${what} and ${named === 1 ? 'Jira story' : 'Jira stories'}`;
  });
  /** The modules the feature has already, listed above the new ones. */
  const existing = $derived((parent?.modules ?? []).map((id) => hub.card(id)).filter((c) => !!c));
  /** The feature once created, so a retry after a failed split only splits. */
  let made = $state<Card | null>(null);

  onMount(() => {
    dialog.showModal();
    if (parent) modules = [blankMod()];
  });

  async function addModule() {
    modules.push(blankMod());
    await tick();
    dialog.querySelector<HTMLInputElement>(`[data-module="${modules[modules.length - 1].key}"]`)?.focus();
  }

  async function save(e: SubmitEvent) {
    e.preventDefault();
    error = null;
    const mods = modules.filter((m) => m.title.trim());
    if (!parent && !form.title.trim()) return void (error = 'Name the feature.');
    if (parent && !mods.length) return void (error = 'Name at least one module.');
    busy = true;
    try {
      const target =
        parent ??
        made ??
        (await hubApi.create({
          title: form.title.trim(),
          description: form.description,
          priority: form.priority,
          target_date: form.target_date || null,
          assignee: form.assignee || null,
          repo: form.repo || null,
          jira_key: form.jira_key.trim() || null,
          release_notes: form.release_notes,
          jira_story: !!jiraProject && featureStory && !form.jira_key.trim(),
        }));
      if (!parent) made = target;
      if (mods.length) {
        await hubApi.split(target.id, {
          modules: mods.map((m) => ({ title: m.title.trim(), assignee: m.assignee || null, repo: m.repo || null, priority: parent?.priority ?? form.priority })),
          jira_stories: !!jiraProject && moduleStories,
        });
      }
      await hub.load();
      dialog.close();
      hub.open(target.id);
    } catch (err) {
      error = (err as Error).message;
    } finally {
      busy = false;
    }
  }
</script>

<!-- Splitting a card opens over its panel, exactly where the panel is, with a way back to it. -->
<dialog bind:this={dialog} class="drawer" class:over={!!parent} onclose={onclose} aria-labelledby="nf-h">
  <form class="body" onsubmit={save}>
    <header>
      {#if parent}
        <button type="button" class="btn ghost small icon" onclick={() => dialog.close()} aria-label="Back to {parent.id}" title="Back to {parent.id}"><Icon name="back" size={14} /></button>
      {/if}
      <h2 id="nf-h">{parent ? `Split ${parent.id} into modules` : 'New feature'}</h2>
      <span class="grow"></span>
      <span class="hint"><kbd>Esc</kbd> close</span>
      <button type="button" class="btn ghost small icon" onclick={() => dialog.close()} aria-label="Close" title="Close"><Icon name="close" size={14} /></button>
    </header>

    {#if parent}
      <p class="lead">{parent.title}</p>
    {:else}
      <label class="field">Feature name<input name="title" bind:value={form.title} maxlength="300" placeholder="What the customer gets" required /></label>
      <label class="field">Description (optional)<textarea rows="3" bind:value={form.description} placeholder="Why it matters, what done looks like"></textarea></label>
      <div class="row">
        <label class="field">Owner
          <select bind:value={form.assignee}>
            <option value="">Unassigned</option>
            {#each hub.board?.people ?? [] as p (p.id)}<option value={p.id}>{p.name ?? p.id}</option>{/each}
          </select>
        </label>
        <label class="field">Priority
          <select bind:value={form.priority}>
            <option value="urgent">Urgent</option><option value="high">High</option><option value="medium">Medium</option><option value="low">Low</option><option value="none">No priority</option>
          </select>
        </label>
        <label class="field">Target date (optional)<input type="date" bind:value={form.target_date} /></label>
      </div>
      <div class="row">
        <label class="field">Repo
          <select bind:value={form.repo}>
            <option value="">No repo</option>
            {#each hub.board?.repos ?? [] as r (r)}<option value={r}>{r}</option>{/each}
          </select>
        </label>
        <label class="field">Jira key (optional)<input bind:value={form.jira_key} maxlength="40" placeholder={jiraProject ? `${jiraProject}-12` : 'ABC-12'} /></label>
      </div>
      {#if jiraProject && !form.jira_key.trim()}
        <label class="check"><input type="checkbox" bind:checked={featureStory} />Create a Jira story for the feature<span class="faint">in {jiraProject}</span></label>
      {/if}
      <label class="field">Release notes (optional)<textarea rows="2" bind:value={form.release_notes} placeholder="Deploy order across repos, flags to turn on"></textarea></label>
    {/if}

    <fieldset class="mods">
      <legend>Modules</legend>
      <p class="faint small hint-line">Each module goes to the person you pick.</p>
      {#if existing.length}
        <ul class="existing" aria-label="Modules it has">
          {#each existing as c (c.id)}
            <li>
              <ColumnIcon column={c.column} /><span class="key">{c.id}</span><span class="ell">{c.title}</span>
              {#if c.assignee}<Avatar who={c.assignee} label={hub.name(c.assignee)} size={16} /><span class="who">{hub.name(c.assignee)}</span>{:else}<span class="faint">Unassigned</span>{/if}
            </li>
          {/each}
        </ul>
      {/if}
      {#if modules.length}<div class="mod head" aria-hidden="true"><span>Module</span><span>Person</span><span>Repo</span><span></span></div>{/if}
      {#each modules as m, i (m.key)}
        <div class="mod">
          <input class="input" data-module={m.key} bind:value={m.title} placeholder="Module {i + 1}" aria-label="Module {i + 1}" maxlength="300" />
          <select class="input" bind:value={m.assignee} aria-label="Module {i + 1} person">
            <option value="">Unassigned</option>
            {#each hub.board?.people ?? [] as p (p.id)}<option value={p.id}>{p.name ?? p.id}</option>{/each}
          </select>
          <select class="input" bind:value={m.repo} aria-label="Module {i + 1} repo">
            <option value="">No repo</option>
            {#each hub.board?.repos ?? [] as r (r)}<option value={r}>{r}</option>{/each}
          </select>
          <button type="button" class="btn ghost small icon" onclick={() => modules.splice(i, 1)} aria-label="Remove module {i + 1}"><Icon name="close" size={13} /></button>
        </div>
      {/each}
      <button type="button" class="btn ghost small add" onclick={addModule}><Icon name="plus" size={13} />Add a module</button>
      {#if jiraProject}
        <label class="check">
          <input type="checkbox" bind:checked={moduleStories} />Create a Jira story for each module
          <span class="faint">Stories go to the {jiraProject} Jira project and link back here.</span>
        </label>
      {:else}
        <p class="faint small">This hub keeps no Jira project, so modules get no Jira stories. You can link a Jira key on a card later.</p>
      {/if}
    </fieldset>

    {#if error}<p class="error" role="alert">{error}</p>{/if}

    <footer>
      <button type="button" class="btn" onclick={() => dialog.close()}>Cancel</button>
      <button class="btn primary" type="submit" disabled={busy}>
        {busy ? 'Saving…' : parent ? addLabel : 'Create feature'}
      </button>
    </footer>
  </form>
</dialog>

<style>
  .drawer {
    margin: 0 0 0 auto;
    height: 100dvh;
    max-height: 100dvh;
    width: min(640px, 100vw);
    border: 0;
    border-left: 1px solid var(--line);
    padding: 0;
    background: var(--surface-app);
    color: var(--text);
    box-shadow: var(--shadow-float);
    overflow-y: auto;
    animation: slide-in 0.2s cubic-bezier(0.23, 1, 0.32, 1);
  }
  @keyframes slide-in {
    from {
      transform: translateX(24px);
      opacity: 0;
    }
  }
  .drawer::backdrop {
    background: var(--scrim);
  }
  .body {
    display: grid;
    gap: var(--s3);
    padding: var(--s4);
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--s2);
  }
  .grow {
    flex: 1;
  }
  .hint {
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .hint kbd {
    margin-right: 2px;
  }
  /* Over the card panel: the panel's own place and shape (SidePanel), so no sliver of it shows. */
  .drawer.over {
    position: fixed;
    inset: 8px 8px 8px auto;
    width: clamp(440px, 46vw, 760px);
    max-width: calc(100vw - 16px);
    height: auto;
    max-height: none;
    border: 0;
    border-radius: var(--radius);
    background: var(--surface-overlay);
    box-shadow: var(--shadow-overlay);
    animation: none;
  }
  .drawer.over::backdrop {
    background: transparent;
  }
  @media (max-width: 960px) {
    .drawer.over {
      width: calc(100vw - 16px);
    }
  }
  @media (max-width: 720px) {
    .drawer.over {
      inset: 0;
      width: 100vw;
      max-width: none;
      border-radius: 0;
    }
  }
  h2 {
    margin: 0;
    font-size: var(--text-lg, 16px);
    font-weight: 600;
  }
  .lead {
    margin: 0;
    color: var(--text-2);
  }
  .row {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(150px, 1fr));
    gap: var(--s3);
  }
  .mods {
    display: grid;
    gap: var(--s2);
    margin: var(--s2) 0 0;
    padding: var(--s3) 0 0;
    border: 0;
    border-top: 1px solid var(--line);
  }
  legend {
    padding: 0;
    margin-bottom: var(--s2);
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-2);
  }
  .hint-line {
    margin: calc(-1 * var(--s2)) 0 var(--s2);
  }
  .existing {
    display: grid;
    margin: 0 0 var(--s2);
    padding: 0;
    list-style: none;
    border-top: 1px solid var(--line);
    font-size: var(--text-sm);
  }
  .existing li {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 36px;
    border-bottom: 1px solid var(--line);
  }
  .key {
    color: var(--text-3);
    font-variant-numeric: tabular-nums;
  }
  .ell {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .who {
    color: var(--text-2);
  }
  .mod {
    display: grid;
    grid-template-columns: minmax(0, 2fr) minmax(0, 1fr) minmax(0, 1fr) auto;
    gap: var(--s2);
    align-items: center;
  }
  .head {
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: 500;
  }
  .add {
    justify-self: start;
  }
  .check {
    display: grid;
    grid-template-columns: auto 1fr;
    align-items: center;
    gap: 2px 6px;
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .check input {
    margin: 0;
    accent-color: var(--accent);
  }
  .check .faint {
    grid-column: 2;
    font-size: var(--text-xs);
  }
  .small {
    margin: 0;
    font-size: var(--text-xs);
  }
  .error {
    margin: 0;
    color: var(--red-ink);
  }
  footer {
    display: flex;
    justify-content: flex-end;
    gap: var(--s2);
    padding-top: var(--s3);
    border-top: 1px solid var(--line);
  }
  @media (max-width: 600px) {
    .mod {
      grid-template-columns: 1fr 1fr auto;
    }
    .mod input {
      grid-column: 1 / -1;
    }
  }
</style>
