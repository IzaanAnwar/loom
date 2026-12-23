<script lang="ts">
  import { tick, onMount, untrack } from 'svelte';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { clock } from '../../lib/clock.svelte';
  import { copyText } from '../../lib/copy';
  import { ending, resumeCommand } from '../../lib/events';
  import { ago, agoText, human, shortRun, tokens } from '../../lib/format';
  import { link, runPath, workPath } from '../../lib/router.svelte';
  import { throttle } from '../../lib/throttle';
  import type { Run, RunView } from '../../lib/types';
  import StatusIcon from '../../lib/icons/StatusIcon.svelte';
  import Crumbs from '../shared/Crumbs.svelte';
  import Timeline from '../shared/Timeline.svelte';

  let { id }: { id: string } = $props();

  let view = $state<RunView | null>(null);
  let error = $state<string | null>(null);
  let req = 0;

  async function load() {
    const mine = ++req;
    try {
      const v = await api.run(id);
      if (mine !== req) return;
      view = v;
      error = null;
      live.runKinds.set(v.run.id, v.run.kind);
    } catch (e) {
      if (mine === req) error = (e as Error).message;
    }
  }
  const later = throttle(() => void load(), 300);

  onMount(() => void load());

  // Fresh while open: any event of this run or of a child run. Only the event is tracked, not the view.
  $effect(() => {
    const e = live.lastEvent;
    if (!e?.run_id) return;
    const children = untrack(() => view?.children ?? []);
    if (e.run_id === id || children.some((c) => c.id === e.run_id) || e.data.parent_run_id === id) later();
  });

  const kindName = (r: Run) => view?.names?.[r.id] ?? (r.kind === 'session' ? 'Session' : human(r.kind));
  const run = $derived(view?.run);
  const end = $derived(view ? ending(view.run, view.events) : null);
  /** LOOM-581: the run's first failed command or test, oldest first, so "what went wrong" is one click. */
  const firstFail = $derived(
    view ? [...view.events].sort((a, b) => a.seq - b.seq).find((e) => e.outcome === 'fail' || e.outcome === 'failed') : undefined,
  );
  /** The failure is usually a routine event (a failed command or test) the timeline folds away: show it, then scroll. */
  let reveal = $state<number | null>(null);
  async function jumpToFailure() {
    if (!firstFail) return;
    reveal = firstFail.seq;
    await tick();
    const el = document.querySelector<HTMLElement>(`[data-seq="${firstFail.seq}"]`);
    el?.scrollIntoView({ block: 'center', behavior: 'smooth' });
    el?.classList.add('flash');
    setTimeout(() => el?.classList.remove('flash'), 1600);
  }
  const resumable = $derived(!!run && ['lost', 'interrupted', 'stalled', 'failed'].includes(run.exec_state) && !run.resumed_by);
  const trail = $derived(
    view?.work
      ? [{ label: 'Board', href: '/' }, { label: view.work.id, href: workPath(view.work.id) }, { label: `${kindName(view.run)} run` }]
      : [{ label: 'Agents', href: '/agents' }, { label: run ? `${kindName(run)} run` : shortRun(id) }],
  );
</script>

<main class="page" data-page="run" data-id={id}>
  <Crumbs {trail} />
  {#if view && run}
    <header class="head">
      <div class="line">
        <span class="state"><StatusIcon state={run.exec_state} />{human(run.exec_state)}</span>
        <button class="copy mono" onclick={() => copyText(run.id, 'the run id')} title="Copy {run.id}">{shortRun(run.id)}</button>
        <span class="spacer"></span>
        <button class="btn small" class:tonal={resumable} onclick={() => copyText(resumeCommand(run.id), 'the resume command')}
          title="Copies the command that resumes it">Restart</button
        >
      </div>
      <h1>
        {kindName(run)}
        {#if view.work}on
          <a href={workPath(view.work.id)} onclick={link}><span class="mono">{view.work.id}</span> {view.work.title}</a>{/if}
      </h1>
    </header>

    {#if end}
      <section class="ending {end.tone}" data-ending={run.exec_state}>
        <strong>{end.title}</strong>
        {#if end.detail}<p>{end.detail}</p>{/if}
        {#if run.resumed_by}
          <p class="muted">Resumed by <a class="mono" href={runPath(run.resumed_by)} onclick={link}>{shortRun(run.resumed_by)}</a></p>
        {/if}
      </section>
    {/if}

    <dl class="facts">
      <dt>Branch</dt>
      <dd>{#if run.branch}<button class="copy mono" onclick={() => copyText(run.branch!)}>{run.branch}</button>{:else}<span class="muted">none</span>{/if}</dd>
      <dt>Worktree</dt>
      <dd>{#if run.cwd}<button class="copy mono" onclick={() => copyText(run.cwd!, 'the worktree path')}>{run.cwd}</button>{:else}<span class="muted">unknown</span>{/if}</dd>
      <dt>Transcript</dt>
      <dd>
        {#if run.transcript_path}
          <button class="copy mono" onclick={() => copyText(run.transcript_path!, 'the transcript path')}>{run.transcript_path}</button>
        {:else}<span class="muted">not recorded</span>{/if}
      </dd>
      <dt>Started</dt>
      <dd title={run.started_at}>{agoText(run.started_at, clock.now)}</dd>
      <dt>{run.ended_at ? 'Ended' : 'Last seen'}</dt>
      <dd title={run.ended_at ?? run.last_seen_at}>{agoText(run.ended_at ?? run.last_seen_at, clock.now)}</dd>
      {#if run.model}<dt>Model</dt><dd class="mono">{run.model}</dd>{/if}
      {#if run.tokens_in + run.tokens_out + run.cache_read + run.cache_write}<dt>Tokens</dt><dd class="mono" title={run.tokens_exact ? 'counted from the transcript' : 'live count, per turn'}>{tokens(run.tokens_in)} in · {tokens(run.tokens_out)} out · {tokens(run.cache_read)} cache read · {tokens(run.cache_write)} cache write</dd>{/if}
      {#if run.domains.length}<dt>Domains</dt><dd>{run.domains.join(', ')}</dd>{/if}
      {#if view.parent}
        <dt>Parent</dt>
        <dd><a href={runPath(view.parent.id)} onclick={link}>{kindName(view.parent)} <span class="mono">{shortRun(view.parent.id)}</span></a> · {human(view.parent.exec_state)}</dd>
      {/if}
      {#if run.resumes_run_id}
        <dt>Resumes</dt>
        <dd><a class="mono" href={runPath(run.resumes_run_id)} onclick={link}>{shortRun(run.resumes_run_id)}</a></dd>
      {/if}
    </dl>

    {#if view.children.length}
      <section>
        <h2>Children <span class="muted">{view.children.length}</span></h2>
        <ul class="children">
          {#each view.children as c (c.id)}
            <li data-child={c.id}>
              <a href={runPath(c.id)} onclick={link}>
                <StatusIcon state={c.exec_state} />
                <span class="kind">{kindName(c)}</span>
                <span class="muted">{human(c.exec_state)}</span>
                <span class="spacer"></span>
                <span class="muted">{ago(c.started_at, clock.now)}</span>
              </a>
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    {#if firstFail}
      <button class="btn small jump" data-first-failure onclick={jumpToFailure}>Jump to the first failure ({firstFail.type}{firstFail.subject ? `: ${firstFail.subject.slice(0, 60)}` : ''})</button>
    {/if}
    <Timeline events={view.events} label="Timeline" {reveal} />
  {:else if error}
    <p class="missing" role="alert">Run {shortRun(id)}: {error}</p>
  {:else}
    <div class="skeleton" aria-busy="true" aria-label="Loading the run"></div>
  {/if}
</main>

<style>
  .jump {
    margin: var(--s2) 0;
  }
  :global(li.flash) {
    outline: 2px solid var(--warning-ink);
    outline-offset: 2px;
    border-radius: var(--radius-sm);
  }
  .page {
    max-width: 880px;
    padding: 16px 24px 48px;
    display: grid;
    gap: 16px;
    grid-template-columns: minmax(0, 1fr);
  }
  .page :global(.crumbs) {
    margin-bottom: 0;
  }
  .head {
    display: grid;
    gap: 4px;
  }
  .line {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    font-size: var(--text-sm);
  }
  .state {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-weight: 600;
  }
  .spacer {
    flex: 1;
  }
  h1 {
    margin: 0;
    font-size: 20px;
    line-height: 1.3;
    letter-spacing: -0.01em;
  }
  h1 a {
    color: inherit;
  }
  h1 .mono {
    font-size: inherit;
  }
  h2 {
    margin: 0 0 4px;
    font-size: var(--text-md);
    font-weight: 600;
  }
  .ending {
    display: grid;
    gap: 2px;
    padding: 8px 12px;
    border: 1px solid var(--divider);
    border-left: 2px solid var(--border);
    border-radius: var(--radius);
    background: var(--card);
  }
  .ending.ok {
    border-left-color: var(--success);
  }
  .ending.warning {
    border-left-color: var(--warning);
  }
  .ending.critical {
    border-left-color: var(--critical);
  }
  .ending p {
    margin: 0;
    font-size: var(--text-sm);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .facts {
    display: grid;
    grid-template-columns: 96px minmax(0, 1fr);
    gap: 4px 12px;
    margin: 0;
    font-size: var(--text-sm);
  }
  dt {
    color: var(--muted);
    font-weight: 600;
  }
  dd {
    margin: 0;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .copy {
    all: unset;
    cursor: copy;
    overflow-wrap: anywhere;
    border-radius: 4px;
    padding: 0 2px;
    margin: 0 -2px;
  }
  .copy:hover {
    background: var(--hover);
  }
  .copy:focus-visible {
    outline: 2px solid var(--brand);
  }
  .children {
    margin: 0;
    padding: 0;
    list-style: none;
    display: grid;
    gap: 1px;
  }
  .children a {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px;
    border-radius: 6px;
    color: inherit;
    font-size: var(--text-sm);
  }
  .children a:hover {
    background: var(--hover);
    text-decoration: none;
  }
  .kind {
    font-weight: 600;
  }
  .missing {
    margin: 0;
    padding: 8px 12px;
    border-radius: var(--radius);
    color: var(--critical-ink);
    background: var(--critical-soft);
  }
  .skeleton {
    height: 160px;
    border-radius: var(--radius);
    background: var(--control-bg);
  }
  @media (max-width: 640px) {
    .page {
      padding: 12px 16px 32px;
    }
    .facts {
      grid-template-columns: 80px minmax(0, 1fr);
    }
  }
</style>
