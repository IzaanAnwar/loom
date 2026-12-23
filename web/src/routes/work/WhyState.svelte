<script lang="ts">
  import { untrack } from 'svelte';
  import { api } from '../../lib/api';
  import { throttle } from '../../lib/throttle';
  import { live } from '../../lib/live.svelte';
  import { STAGE_LABEL } from '../../lib/stages';
  import type { WhyView } from '../../lib/types';

  /** LOOM-581: why the item is in its stage: the fact that put it there, each fact behind it marked as its own or
   *  linked from another item, and what does not add up. `loom work why` prints the same. */
  let { id }: { id: string } = $props();
  let why = $state<WhyView | null>(null);
  // Read again on any event about the item (a new gate, PR or deploy changes the facts, not only the stage); the
  // newest read wins.
  let req = 0;
  function load() {
    const mine = ++req;
    void api.why(id).then(
      (w) => mine === req && (why = w),
      () => mine === req && (why = null),
    );
  }
  const later = throttle(load, 1500);
  $effect(() => {
    void id;
    untrack(load);
  });
  $effect(() => {
    const e = live.lastEvent;
    if (e && e.work_id === untrack(() => id)) later();
  });
  const linked = $derived(why?.facts.filter((f) => !f.own).length ?? 0);
</script>

{#if why}
  <details class="why" data-why open={why.warnings.length > 0}>
    <summary>
      Why {STAGE_LABEL[why.stage]}
      <span class="sub">{why.facts.length} fact{why.facts.length === 1 ? '' : 's'}{linked ? `, ${linked} linked from other items` : ''}</span>
      {#if why.warnings.length}<span class="warn-n">{why.warnings.length} to check</span>{/if}
    </summary>
    {#if why.cause}<p class="cause">Set by {why.cause}{why.cause_own ? '' : ' (not one of its own facts)'}</p>{/if}
    {#each why.warnings as w (w)}<p class="warn" role="note">{w}</p>{/each}
    <ul>
      {#each why.facts as f (f.kind + f.reference)}
        <li class:linked={!f.own}>
          <span class="k">{f.own ? f.kind : `${f.kind}, linked`}</span>
          {#if f.reference.startsWith('https://')}<a href={f.reference} target="_blank" rel="noopener">{f.what}</a>{:else}<span>{f.what}</span>{/if}
          {#if f.note}<span class="note">{f.note}</span>{/if}
        </li>
      {/each}
    </ul>
  </details>
{/if}

<style>
  .why {
    border: 1px solid var(--line);
    border-radius: var(--radius);
    padding: var(--s2) var(--s3);
    font-size: var(--text-sm);
    background: var(--surface);
  }
  summary {
    cursor: pointer;
    font-weight: 600;
    display: flex;
    gap: var(--s2);
    align-items: baseline;
  }
  .sub {
    font-weight: 400;
    color: var(--text-2);
    font-size: var(--text-xs);
  }
  .warn-n {
    margin-left: auto;
    font-size: var(--text-xs);
    color: var(--warning-ink);
  }
  .cause {
    margin: var(--s2) 0 0;
    color: var(--text-2);
  }
  .warn {
    margin: var(--s2) 0 0;
    color: var(--warning-ink);
  }
  ul {
    list-style: none;
    margin: var(--s2) 0 0;
    padding: 0;
    display: grid;
    gap: 4px;
  }
  li {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    align-items: baseline;
  }
  .k {
    font-size: var(--text-xs);
    color: var(--text-2);
    min-width: 92px;
  }
  .linked .k {
    color: var(--warning-ink);
  }
  .note {
    font-size: var(--text-xs);
    color: var(--text-2);
  }
</style>
