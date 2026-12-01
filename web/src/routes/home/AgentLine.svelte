<script lang="ts">
  import { clock } from '../../lib/clock.svelte';
  import { copyText } from '../../lib/copy';
  import { resumeCommand } from '../../lib/events';
  import { ago, agoText, clockTime, doing, execTone, human } from '../../lib/format';
  import { link, runPath, workPath } from '../../lib/router.svelte';
  import type { AgentRow } from '../../lib/types';
  import StatusIcon from '../../lib/icons/StatusIcon.svelte';
  import { stopText } from './words';

  let { r, depth = 0 }: { r: AgentRow; depth?: number } = $props();

  const KIND: Record<string, string> = { session: 'Session', builder: 'Builder', reviewer: 'Reviewer', other: 'Agent' };
  const ended = $derived(['lost', 'interrupted', 'killed', 'failed', 'completed'].includes(r.exec_state));
  const command = $derived(r.resume_command ?? (r.stop ? resumeCommand(r.id) : null));
  const model = $derived(r.model?.replace(/^claude-/, '') ?? null);
  const running = $derived(ended && r.ended_at ? `ran ${ago(r.started_at, Date.parse(r.ended_at))}` : ago(r.started_at, clock.now));
</script>

<li class="agent {execTone(r.exec_state)}" style:--depth={depth} data-agent={r.id} data-state={r.exec_state}>
  <a class="main" href={runPath(r.id)} onclick={link}>
    <span class="top">
      <StatusIcon state={r.exec_state} />
      <span class="kind">{KIND[r.kind] ?? human(r.kind)}</span>
      <span class="state">{human(r.exec_state)}</span>
      {#if model}<span class="muted model">{model}</span>{/if}
      <span class="spacer"></span>
      <span class="muted age" title="started {r.started_at}">{running}</span>
    </span>
    {#if r.stop}
      <span class="why" title={r.stop.message ?? ''}>{stopText(r.stop, clock.now)}</span>
    {/if}
    {#if r.last}
      <span class="last muted" title={clockTime(r.last.ts)}>{doing(r.last)} · {agoText(r.last.ts, clock.now)}</span>
    {/if}
  </a>
  <span class="facts">
    {#if r.work}
      <a class="item" href={workPath(r.work.id)} onclick={link} title={r.work.title}><span class="mono">{r.work.id}</span> {r.work.title}</a>
    {/if}
    {#if r.waiting_on_background}
      <span class="chip waiting" title="Quiet while its own background work runs">waiting on {r.jobs_open ? `${r.jobs_open} job${r.jobs_open === 1 ? '' : 's'}` : ''}{r.jobs_open && r.children_live ? ' and ' : ''}{r.children_live ? `${r.children_live} subagent${r.children_live === 1 ? '' : 's'}` : ''}</span>
    {:else if r.jobs_open}
      <span class="chip" title="Background shells it started">{r.jobs_open} background job{r.jobs_open === 1 ? '' : 's'}</span>
    {/if}
    {#if r.resumes}<span class="chip" title="Runs this one continues">resumed {r.resumes}×</span>{/if}
    {#if command}
      <button class="copy" onclick={() => copyText(command, 'the resume command')} title={command} aria-label="Copy the resume command for {r.id}"
        >Restart</button
      >
    {/if}
  </span>
</li>

<style>
  .agent {
    display: grid;
    gap: 2px;
    margin-left: calc(var(--depth) * 16px);
    padding: 6px 8px;
    border: 1px solid var(--divider);
    border-radius: var(--radius);
    background: var(--card);
    font-size: var(--text-sm);
    min-width: 0;
  }
  .main {
    display: grid;
    gap: 2px;
    min-width: 0;
    color: inherit;
  }
  .main:hover {
    text-decoration: none;
  }
  .main:hover .kind {
    text-decoration: underline;
  }
  .top {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }
  .kind {
    font-weight: 600;
  }
  .state {
    color: var(--muted);
  }
  .critical .state,
  .critical .why {
    color: var(--critical-ink);
  }
  .warning .state,
  .warning .why {
    color: var(--warning-ink);
  }
  .model {
    font-family: var(--mono);
    font-size: var(--text-xs);
  }
  .spacer {
    flex: 1;
  }
  .age {
    white-space: nowrap;
  }
  .last,
  .item {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .facts {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }
  .facts:empty {
    display: none;
  }
  .item {
    flex: 1 1 160px;
    color: var(--fg);
  }
  .copy {
    margin-left: auto;
    min-height: 22px;
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius-pill);
    background: transparent;
    font-size: var(--text-xs);
    font-weight: 600;
    cursor: copy;
  }
  .copy:hover {
    background: var(--hover);
  }
</style>
