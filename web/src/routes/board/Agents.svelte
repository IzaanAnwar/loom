<script lang="ts">
  import { live } from '../../lib/live.svelte';
  import { clock } from '../../lib/clock.svelte';
  import { copyText } from '../../lib/copy';
  import { resumeCommand } from '../../lib/events';
  import { doing, ago, agoText, clockTime, execTone, human } from '../../lib/format';
  import { link, runPath } from '../../lib/router.svelte';
  import type { AgentRow } from '../../lib/types';
  import StatusIcon from '../../lib/icons/StatusIcon.svelte';

  const GONE = new Set(['lost', 'interrupted']);
  const gone = (r: AgentRow) => GONE.has(r.exec_state);
  const kindName = (r: AgentRow) => r.name || (r.kind === 'session' ? (r.session_name ?? 'Session') : human(r.kind));

  const rows = $derived(
    [...live.agents].sort((a, b) => Number(gone(b)) - Number(gone(a)) || a.started_at.localeCompare(b.started_at)),
  );
</script>

<section class="rail-block agents" aria-labelledby="agents-h">
  <h2 id="agents-h">Agents <span class="count">{rows.length}</span></h2>
  {#if rows.length}
    <ul>
      {#each rows as r (r.id)}
        <li class={execTone(r.exec_state)} class:gone={gone(r)} data-agent={r.id} data-state={r.exec_state}>
          {#if gone(r)}
            <a class="row" href={runPath(r.id)} onclick={link} title="{human(r.exec_state)} since {r.last_seen_at}">
              <StatusIcon state={r.exec_state} />
              <span class="line">
                <span class="kind">{kindName(r)}</span>{#if r.work}<span class="sep">·</span><span class="mono">{r.work.id}</span>{/if}<span
                  class="sep">·</span
                ><span class="why">{r.exec_state} {ago(r.last_seen_at, clock.now)}</span>
              </span>
            </a>
            <button
              class="resume"
              onclick={() => copyText(resumeCommand(r.id), 'the resume command')}
              title={resumeCommand(r.id)}
              aria-label="Copy the resume command for this {kindName(r).toLowerCase()} run">Resume</button
            >
          {:else}
            <a class="row" href={runPath(r.id)} onclick={link}>
              <span class="top">
                <StatusIcon state={r.exec_state} />
                <span class="kind">{kindName(r)}</span>
                {#if r.work}<span class="item" title={r.work.title}><span class="mono">{r.work.id}</span> {r.work.title}</span>{/if}
                <span class="age muted" title="started {r.started_at}">{ago(r.started_at, clock.now)}</span>
              </span>
              {#if r.exec_state !== 'running'}<span class="chip {execTone(r.exec_state)}">{human(r.exec_state)}</span>{/if}
              {#if r.last}
                <span class="last muted" title={clockTime(r.last.ts)}>{doing(r.last)} · {agoText(r.last.ts, clock.now)}</span>
              {/if}
            </a>
          {/if}
        </li>
      {/each}
    </ul>
  {:else}
    <p class="muted empty">No agents running. Start one with <code>loom run start --work ITEM-n</code>.</p>
  {/if}
</section>

<style>
  h2 {
    margin: 0 0 8px;
    font-size: var(--text-md);
    font-weight: 600;
  }
  .count {
    color: var(--muted);
    font-weight: 600;
    margin-left: 4px;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 4px;
  }
  li {
    display: flex;
    align-items: center;
    gap: 4px;
    min-width: 0;
    border-radius: var(--radius);
    border: 1px solid var(--divider);
    background: var(--card);
    font-size: var(--text-sm);
  }
  .row {
    flex: 1;
    display: grid;
    gap: 2px;
    min-width: 0;
    padding: 4px 8px;
    border-radius: var(--radius);
    color: inherit;
  }
  .row:hover {
    text-decoration: none;
    background: var(--hover);
  }
  .gone .row {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .line {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sep {
    margin: 0 4px;
    color: var(--muted);
  }
  .why {
    color: var(--critical-ink);
  }
  .warning .why {
    color: var(--warning-ink);
  }
  .top {
    display: flex;
    align-items: baseline;
    gap: 8px;
    min-width: 0;
  }
  .kind {
    font-weight: 600;
    white-space: nowrap;
  }
  .item {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .age {
    margin-left: auto;
    white-space: nowrap;
  }
  .last {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .chip {
    justify-self: start;
  }
  .resume {
    flex: none;
    margin-right: 4px;
    min-height: 22px;
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius-pill);
    background: transparent;
    font-size: var(--text-xs);
    font-weight: 600;
    cursor: copy;
  }
  .resume:hover {
    background: var(--hover);
  }
  .empty {
    margin: 0;
    font-size: var(--text-sm);
  }
</style>
