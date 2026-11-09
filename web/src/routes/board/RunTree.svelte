<script lang="ts">
  import type { RunNode } from '../../lib/types';
  import RunRow from './RunRow.svelte';

  let { runs }: { runs: RunNode[] } = $props();

  const sessions = $derived(
    Object.entries(
      runs.reduce<Record<string, RunNode[]>>((groups, r) => {
        (groups[r.session_id ?? ''] ??= []).push(r);
        return groups;
      }, {}),
    ),
  );
</script>

{#if runs.length}
  {#each sessions as [session, roots] (session)}
    <div class="session">
      <div class="label muted">
        Session <span class="mono" title={session}>{session ? session.slice(0, 8) : 'none'}</span>
      </div>
      <ul class="roots">
        {#each roots as run (run.id)}
          <RunRow {run} />
        {/each}
      </ul>
    </div>
  {/each}
{:else}
  <p class="muted none">No runs yet.</p>
{/if}

<style>
  .session {
    min-width: 0;
  }
  .session + .session {
    margin-top: 8px;
  }
  .label {
    font-size: var(--text-xs);
    font-weight: 600;
    margin-bottom: 2px;
  }
  .roots {
    margin: 0;
    padding: 0 0 0 8px;
    border-left: 1px solid var(--divider);
  }
  .none {
    margin: 0;
    font-size: var(--text-sm);
  }
</style>
