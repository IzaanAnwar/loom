<script lang="ts">
  import type { Rule } from '../../lib/types';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { clock } from '../../lib/clock.svelte';
  import { agoText } from '../../lib/format';
  import PageHeader from '../../shell/PageHeader.svelte';

  let rules = $state<Rule[] | null>(null);
  let text = $state('');
  let source = $state('');
  let scope = $state('all');
  let busy = $state(false);

  async function load() {
    rules = await api.rules().catch(() => rules ?? []);
  }
  $effect(() => void load());

  async function act(fn: () => Promise<unknown>, done: string) {
    busy = true;
    try {
      await fn();
      live.toast(done, 'info');
      await load();
    } catch (e) {
      live.toast((e as Error).message);
    } finally {
      busy = false;
    }
  }
  function retire(r: Rule) {
    const why = prompt(`Why does ${r.id} no longer hold?`);
    if (why?.trim()) void act(() => api.retireRule(r.id, why.trim()), `${r.id} retired`);
  }
  function add(e: SubmitEvent) {
    e.preventDefault();
    void act(() => api.addRule({ text, source: source || text, scope }), 'Rule recorded').then(() => {
      text = '';
      source = '';
    });
  }
  const proposed = $derived((rules ?? []).filter((r) => r.status === 'proposed'));
  const active = $derived((rules ?? []).filter((r) => r.status === 'active'));
  const retired = $derived((rules ?? []).filter((r) => r.status === 'retired'));
</script>

<main data-page="rules">
  <PageHeader title="Rules" icon="flag"></PageHeader>
  <div class="page">
    <p class="lead">Your rules, in your words. Every session reads them, and a question one already answers never reaches you.</p>
    {#if rules === null}
      <div class="skeleton" aria-busy="true"></div>
    {:else}
      {#if proposed.length}
        <h2>Agents heard these; confirm to put them in force</h2>
        <ul>
          {#each proposed as r (r.id)}
            <li class="rule proposed">
              <p class="text">{r.text}</p>
              <p class="src">“{r.source}” · {r.scope} · {agoText(r.added_at, clock.now)}</p>
              <div class="acts">
                <button class="btn small primary" disabled={busy} onclick={() => act(() => api.confirmRule(r.id), `${r.id} is in force`)}>Confirm</button>
                <button class="btn small ghost" disabled={busy} onclick={() => retire(r)}>Not a rule</button>
              </div>
            </li>
          {/each}
        </ul>
      {/if}
      <h2>In force</h2>
      {#if active.length}
        <ul>
          {#each active as r (r.id)}
            <li class="rule">
              <p class="text">{r.text}</p>
              <p class="src">“{r.source}” · {r.scope}{r.answer ? ` · answers “${r.answer}” when a question says ${r.when_words.join(' + ')}` : ''}{r.gate ? ` · passes ${r.gate} gates when nothing fails` : ''}</p>
              <div class="acts"><button class="btn small ghost" disabled={busy} onclick={() => retire(r)}>Retire</button></div>
            </li>
          {/each}
        </ul>
      {:else}
        <p class="muted">No rules yet. Add one below, or tell a session and it proposes one here.</p>
      {/if}
      <form class="add" onsubmit={add}>
        <h2>Add a rule</h2>
        <label>The rule <input bind:value={text} required maxlength="500" placeholder="Merge reviewed, green PRs without asking me" /></label>
        <label>Your words (optional) <input bind:value={source} maxlength="2000" placeholder="you do not need to ask me again" /></label>
        <label>Where it holds
          <select bind:value={scope}><option value="all">everywhere</option><option value="loom">loom itself</option></select>
        </label>
        <button class="btn primary small" type="submit" disabled={busy || !text.trim()}>Add</button>
      </form>
      {#if retired.length}
        <details>
          <summary>{retired.length} retired</summary>
          <ul>{#each retired as r (r.id)}<li class="rule old"><p class="text">{r.text}</p><p class="src">{r.retired_why}</p></li>{/each}</ul>
        </details>
      {/if}
    {/if}
  </div>
</main>

<style>
  .page {
    max-width: 760px;
    padding: 16px 16px 48px;
    display: grid;
    gap: 12px;
  }
  .lead {
    margin: 0;
    font-size: var(--text-md);
  }
  h2 {
    margin: 8px 0 0;
    font-size: var(--text-sm);
    font-weight: 600;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 8px;
  }
  .rule {
    display: grid;
    gap: 4px;
    padding: 10px 12px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    min-width: 0;
  }
  .rule.proposed {
    border-color: var(--warning-ink);
  }
  .rule.old {
    opacity: 0.7;
  }
  .text {
    margin: 0;
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .src {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--text-muted);
    overflow-wrap: anywhere;
  }
  .acts {
    display: flex;
    gap: 6px;
  }
  .add {
    display: grid;
    gap: 8px;
  }
  .add label {
    display: grid;
    gap: 4px;
    font-size: var(--text-sm);
  }
  .add input,
  .add select {
    min-height: 36px;
    min-width: 0;
  }
  .skeleton {
    height: 120px;
    border-radius: var(--radius);
    background: var(--control-bg);
  }
</style>
