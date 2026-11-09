<script lang="ts">
  import type { RunNode } from '../../lib/types';
  import { clock } from '../../lib/clock.svelte';
  import { live as board } from '../../lib/live.svelte';
  import { ago, clockTime, describe, execTone, human, shortRun, tokens } from '../../lib/format';
  import { link, runPath } from '../../lib/router.svelte';
  import RunRow from './RunRow.svelte';
  import StatusIcon from '../../lib/icons/StatusIcon.svelte';

  let { run, depth = 0 }: { run: RunNode; depth?: number } = $props();

  const live = $derived(['running', 'validating', 'awaiting_owner', 'stalled'].includes(run.exec_state));
  let open = $state<boolean | null>(null);
  const showTail = $derived(open ?? live);
</script>

<li class="run" style:--depth={depth} data-run={run.id}>
  <div class="row">
    <button class="toggle" aria-expanded={showTail} onclick={() => (open = !showTail)}>
      <StatusIcon state={run.exec_state} />
      <span class="state {execTone(run.exec_state)}">{human(run.exec_state)}</span>
      <span class="kind">{human(run.kind)}</span>
      <span class="mono muted branch" title={run.cwd ?? ''}>{run.branch ?? ''}</span>
      {#if run.tokens_in + run.tokens_out > 0}
        <span class="muted mono" title="tokens in / out, plus {tokens(run.cache_read)} cache read and {tokens(run.cache_write)} cache write">{tokens(run.tokens_in)}/{tokens(run.tokens_out)}</span>
      {/if}
      <span class="muted" title="last seen {run.last_seen_at}">
        {run.ended_at ? `ended ${ago(run.ended_at, clock.now)}` : `seen ${ago(run.last_seen_at, clock.now)}`}
      </span>
    </button>
    <a class="open mono" href={runPath(run.id)} onclick={link} title="Open the run page ({run.id})">{shortRun(run.id)}</a>
  </div>
  {#if showTail}
    <div class="detail">
      {#if run.end_reason || run.summary}
        <p class="summary">{run.summary ?? run.end_reason}</p>
      {/if}
      {#if run.resumed_by}
        <p class="muted">Resumed by <a class="mono" href={runPath(run.resumed_by)} onclick={link}>{shortRun(run.resumed_by)}</a></p>
      {/if}
      {#if run.tail.length}
        <ol class="tail" aria-label="Last events of {shortRun(run.id)}">
          {#each run.tail as e (e.seq)}
            <li><span class="mono muted">{clockTime(e.ts)}</span> {describe(e, board.runKinds)}</li>
          {/each}
        </ol>
      {:else}
        <p class="muted">No events yet.</p>
      {/if}
      {#if run.model || run.transcript_path}
        <p class="muted meta mono">{run.model ?? ''} {run.transcript_path ?? ''}</p>
      {/if}
    </div>
  {/if}
  {#if run.children.length}
    <ul class="children">
      {#each run.children as child (child.id)}
        <RunRow run={child} depth={depth + 1} />
      {/each}
    </ul>
  {/if}
</li>

<style>
  .run {
    list-style: none;
    min-width: 0;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 4px;
    min-width: 0;
    border-radius: 6px;
  }
  .row:hover {
    background: var(--hover);
  }
  .toggle {
    flex: 1;
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    padding: 4px 4px;
    border: 0;
    background: none;
    text-align: left;
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .toggle > * {
    white-space: nowrap;
  }
  .open {
    flex: none;
    padding: 0 4px;
    font-size: var(--text-xs);
  }
  .state {
    color: var(--muted);
  }
  .state.critical {
    color: var(--critical-ink);
  }
  .state.warning {
    color: var(--warning-ink);
  }
  .kind {
    font-weight: 600;
  }
  .branch {
    flex: 1 1 0;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .detail {
    margin: 0 0 4px 12px;
    padding-left: 8px;
    border-left: 1px solid var(--divider);
    font-size: var(--text-sm);
  }
  .detail p {
    margin: 2px 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .summary {
    max-height: 7.5em;
    overflow: auto;
  }
  .meta {
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }
  .tail {
    margin: 2px 0;
    padding: 0;
    list-style: none;
    display: grid;
    gap: 1px;
  }
  .tail li {
    overflow-wrap: anywhere;
  }
  .children {
    margin: 0 0 0 12px;
    padding: 0 0 0 8px;
    border-left: 1px solid var(--divider);
  }
</style>
