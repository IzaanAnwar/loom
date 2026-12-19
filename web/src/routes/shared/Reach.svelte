<script lang="ts">
  import type { Reach } from '../../lib/types';
  import { sessionPath, link } from '../../lib/router.svelte';

  /** LOOM-311: sessions loom can't reach and sessions not answering, each with why and the fix. Renders nothing when all are reachable. */
  /** `folded` (LOOM-579): one line that opens to the list, for pages whose own work comes first. */
  let { reach, folded = false }: { reach: Reach | undefined; folded?: boolean } = $props();
  const count = $derived((reach?.unreachable.length ?? 0) + (reach?.not_answering.length ?? 0));

  const hhmm = (ts: string) => new Date(ts).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false });
</script>

{#snippet items(reach: Reach)}
    <ul>
      {#each reach.unreachable as u (u.session_id)}
        <li data-unreachable={u.cause}>
          <p class="what">
            <a href={sessionPath(u.session_id)} onclick={link}>{u.name}</a> can't be reached (since {hhmm(u.since)}): {u.why}.
          </p>
          <details class="fix"><summary>How to fix it</summary>{u.fix}</details>
        </li>
      {/each}
      {#each reach.not_answering as n (`${n.request}-${n.name}`)}
        <li data-not-answering={n.request}>
          <p class="what">
            <a href={sessionPath(n.session_id)} onclick={link}>{n.name}</a> isn't answering (since {hhmm(n.since)}): {n.request} from {n.from}.
          </p>
          <p class="fix">Why: {n.why}.</p>
        </li>
      {/each}
    </ul>
{/snippet}

{#if reach && count > 0}
  {#if folded}
    <details class="folded" data-reach>
      <summary>{count} session{count === 1 ? '' : 's'} loom can't reach or that aren't answering</summary>
      {@render items(reach)}
    </details>
  {:else}
    <section class="block reach" aria-labelledby="reach-h" data-reach>
      <header><h2 id="reach-h">Sessions loom can't reach</h2></header>
      {@render items(reach)}
    </section>
  {/if}
{/if}

<style>
  .folded {
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .folded summary {
    cursor: pointer;
    color: var(--warning-ink);
  }
  .folded ul {
    margin-top: var(--s2);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--s3);
  }
  li {
    display: grid;
    gap: 2px;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  p {
    margin: 0;
  }
  .fix {
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  h2 {
    color: var(--warning-ink);
  }
</style>
