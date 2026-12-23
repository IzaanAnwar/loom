<script lang="ts">
  import { onMount } from 'svelte';
  import { throttle } from '../../lib/throttle';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { clock } from '../../lib/clock.svelte';
  import { agoText } from '../../lib/format';
  import { decisionPath, link } from '../../lib/router.svelte';
  import IdRef from '../../lib/IdRef.svelte';
  import PageHeader from '../../shell/PageHeader.svelte';
  import type { Digest, DigestLine } from '../../lib/types';

  /** LOOM-589: the owner's day on one page, from facts: what reached prod, what waits for a release, what is blocked
   *  and for how long, the decisions that are aging, and what the owner holds that nobody touched for a week. */
  let digest = $state<Digest | null>(null);
  let failed = $state(false);
  async function load() {
    try {
      digest = await api.digest();
      failed = false;
    } catch {
      failed = true;
    }
  }
  // Only what a digest shows changes it: stages, releases, decisions, evidence and runs, not every tool call.
  const later = throttle(() => void load(), 2000);
  onMount(() => void load());
  $effect(() => {
    const e = live.lastEvent;
    if (e && /^(work\.stage|release\.|decision\.|evidence\.|run\.(started|ended|lost))/.test(e.type)) later();
  });
  const sections = $derived(
    digest
      ? ([
          ['Reached prod today', digest.reached_prod, 'Nothing reached prod in the last day.'],
          ['QA verified, waiting for a release', digest.verified_waiting, 'Nothing waits for a release.'],
          ['Blocked', digest.blocked, 'Nothing is blocked.'],
          ['Decisions open a day or more', digest.aging_decisions, 'No decision has waited a day.'],
          ['Yours, untouched for a week', digest.stale_owned, 'Everything you hold moved this week.'],
        ] as [string, DigestLine[], string][])
      : [],
  );
</script>

<main data-page="digest">
  <PageHeader title="Digest" icon="list" sub="your day, from the record" />
  <div class="page">
    {#if failed && !digest}
      <p class="muted">Couldn't read the digest. <button class="btn small" onclick={load}>Retry</button></p>
    {:else if !digest}
      <p class="muted">Loading…</p>
    {:else}
      {#each sections as [title, rows, empty] (title)}
        <section aria-label={title} data-digest={title}>
          <h2>{title} <span class="n">{rows.length}</span></h2>
          {#if rows.length === 0}
            <p class="muted">{empty}</p>
          {:else}
            <ul>
              {#each rows as l (l.id)}
                <li>
                  {#if /^D-\d+$/.test(l.id)}<a class="mono" href={decisionPath(l.id)} onclick={link}>{l.id}</a> <span>{l.title}</span>{:else}<IdRef id={l.id} title={l.title} />{/if}
                  <span class="note">{l.note}{l.at ? ` · ${agoText(l.at, clock.now)}` : ''}</span>
                </li>
              {/each}
            </ul>
          {/if}
        </section>
      {/each}
    {/if}
  </div>
</main>

<style>
  .page {
    max-width: 880px;
    padding: var(--s3) var(--s5) 48px;
    display: grid;
    gap: var(--s5);
  }
  h2 {
    margin: 0 0 var(--s2);
    font-size: var(--text-md);
    font-weight: 600;
  }
  .n {
    color: var(--text-2);
    font-weight: 400;
    font-variant-numeric: tabular-nums;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
  }
  li {
    display: grid;
    gap: 2px;
    padding: var(--cell-y) var(--cell-x);
    border-bottom: 1px solid var(--line);
    font-size: var(--text-sm);
    min-width: 0;
  }
  li:last-child {
    border-bottom: 0;
  }
  .note {
    font-size: var(--text-xs);
    color: var(--text-2);
  }
  .mono {
    font-family: var(--mono);
    color: var(--accent-ink);
    text-decoration: none;
  }
  .muted {
    color: var(--text-2);
    margin: 0;
  }
  @media (max-width: 720px) {
    .page {
      padding: var(--s3) var(--s4) 48px;
    }
  }
</style>
