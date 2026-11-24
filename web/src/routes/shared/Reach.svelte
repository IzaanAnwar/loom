<script lang="ts">
  import type { Reach } from '../../lib/types';
  import { sessionPath, link } from '../../lib/router.svelte';

  /** CER-311: sessions loom can't reach and sessions not answering, each with why and the fix. Renders nothing when all are reachable. */
  let { reach }: { reach: Reach | undefined } = $props();

  const hhmm = (ts: string) => new Date(ts).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false });
</script>

{#if reach && (reach.unreachable.length || reach.not_answering.length)}
  <section class="block reach" aria-labelledby="reach-h" data-reach>
    <header><h2 id="reach-h">Sessions loom can't reach</h2></header>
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
  </section>
{/if}

<style>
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
