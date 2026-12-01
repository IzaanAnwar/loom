<script lang="ts">
  import type { Decision } from '../../lib/types';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { clock } from '../../lib/clock.svelte';
  import { ago, human } from '../../lib/format';
  import { decisionPath, link, route, workPath } from '../../lib/router.svelte';
  import Markdown from '../../lib/Markdown.svelte';
  import TaskBody from './TaskBody.svelte';
  import NowCard from '../now/NowCard.svelte';
  import type { NowCard as Card } from '../../lib/types';

  /** `confirms`: an agent's relayed answer stands in for the owner's own act, which is still owed (CER-611). */
  let { d, showWork = true, confirms = false }: { d: Decision; showWork?: boolean; confirms?: boolean } = $props();

  let answer = $state('');
  let note = $state('');
  let busy = $state(false);
  let confirmDrop = $state(false);

  const open = $derived(d.state === 'open');
  const waiting = $derived(open && d.stage === 'awaiting_review');
  const here = $derived(route.path === decisionPath(d.id));
  const task = $derived(d.kind === 'task');
  /** CER-645: an open question or approval shows as the one ask card Needs you shows; a task keeps its body view. */
  const asCard = $derived(open && !task && d.kind !== 'note');
  /** D-1023: a merge gate someone else passed or dropped, or the owner held, may still wait on the owner's own
   *  Approve (`passed_by`, `held`). */
  const maybeOwed = $derived(!open && d.gate_for === 'merge');
  let card = $state<Card | null>(null);
  const owed = $derived(maybeOwed && (!!card?.passed_by || !!card?.held));
  const shown = $derived((asCard && !!card) || owed);
  $effect(() => {
    if (!asCard && !maybeOwed) return;
    const id = d.id;
    void d.state;
    api.card(id).then(
      (c) => {
        if (id === d.id) card = c;
      },
      () => (card = null),
    );
  });
  /** CER-507: an agent passing a gate says why; the board shows it, or that none was recorded. */
  const agentGate = $derived(!!d.gate_for && d.answer_from?.via === 'session');

  async function run(fn: () => Promise<unknown>) {
    busy = true;
    const ok = await live.resolveDecision(d.id, fn, d.work_id);
    busy = false;
    if (ok) {
      answer = '';
      note = '';
    }
  }

  function reply(option: string) {
    const extra = note.trim();
    void run(() => api.answer(d.id, extra ? `${option} — ${extra}` : option));
  }

  function send(e?: SubmitEvent) {
    e?.preventDefault();
    const text = answer.trim();
    if (text) void run(() => api.answer(d.id, text));
  }
</script>

<article class="decision" class:gate={!!d.gate_for} data-decision={d.id} aria-label="{d.id} {d.what}">
  {#if !shown || waiting}<header>
    {#if here}<span class="mono">{d.id}</span>{:else}<a class="mono" href={decisionPath(d.id)} onclick={link}>{d.id}</a>{/if}
    {#if d.gate_for}<span class="chip warning">gate: {d.gate_for}</span>{/if}
    {#if waiting}<span class="chip" title="The PR needs a passing review on its head and green checks before this reaches Needs me">Waiting on review</span>{/if}
    {#if d.gate_for}{:else if d.kind !== 'decision'}<span class="tag">{human(d.kind)}</span>{/if}
    {#if showWork && d.work_id}<a class="mono work" href={workPath(d.work_id)} onclick={link}>{d.work_id}</a>{/if}
    <span class="spacer"></span>
    {#if open && asCard && card}{:else if open}
      <span class="muted" title={d.opened_at}>{ago(d.opened_at, clock.now)}</span>
    {:else}
      {#if confirms}<span class="chip warning" data-confirms>Waits for your approval</span>
      {:else}<span class="chip {d.state === 'answered' ? 'ok' : ''}">{human(d.state)}</span>{/if}
    {/if}
  </header>{/if}
  {#if shown && card}
    <NowCard {card} />
  {:else}<p class="what">{d.what}</p>{/if}
  {#if asCard || owed}{:else if task}
    <TaskBody id={d.id} ask={d.ask} />
  {:else if d.ask && d.ask !== d.what}<div class="ask muted"><Markdown text={d.ask} cut={here ? 900 : 300} copy="the question" /></div>{/if}
  {#if waiting}<p class="muted waiting">Agents are still reviewing this PR. You can answer now, or wait until it shows in Needs me.</p>{/if}

  {#if open}
    {#if asCard}{:else if task}
      <div class="reply" role="group" aria-label="Answer {d.id}">
        {#each d.options as o (o)}
          <button type="button" class="opt" disabled={busy} onclick={() => reply(o)}>{o}</button>
        {/each}
        <label class="sr-only" for="note-{d.id}">Note with the answer to {d.id}</label>
        <input id="note-{d.id}" class="input" placeholder="Add a note (optional)" bind:value={note} />
      </div>
    {:else if d.kind !== 'note'}
      <form class="reply" onsubmit={send}>
        {#each d.options as o (o)}
          <button type="button" class="opt" aria-pressed={answer === o} onclick={() => (answer = answer === o ? '' : o)}>{o}</button>
        {/each}
        <label class="sr-only" for="ans-{d.id}">Answer {d.id}</label>
        <input id="ans-{d.id}" class="input" placeholder={d.options.length ? 'or write an answer' : 'Your answer'} bind:value={answer} />
        <button class="btn tonal small" type="submit" disabled={busy || !answer.trim()} aria-label="Send answer">Send</button>
      </form>
    {/if}
    <footer class="muted">
      {#if d.unblocks}<span class="unblocks" title="Unblocks: {d.unblocks}">Unblocks {d.unblocks}</span>{/if}
      <span class="spacer"></span>
      {#if d.gate_for !== 'merge'}<button class="text" disabled={busy} onclick={() => run(() => api.done(d.id))}>Mark done</button>{/if}
      {#if d.gate_for === 'merge'}{:else if confirmDrop}
        <button class="text danger" disabled={busy} onclick={() => run(() => api.drop(d.id))}>Confirm drop</button>
        <button class="text" onclick={() => (confirmDrop = false)}>Keep</button>
      {:else}
        <button class="text" disabled={busy} onclick={() => (confirmDrop = true)}>Drop</button>
      {/if}
    </footer>
  {:else if d.answer && !confirms && !owed}
    <p class="answer">
      <span class="muted">{d.answered_by ?? 'Answered'}{d.answered_grant ? ' (full access)' : ''}:</span>
      {d.answer}
      {#if agentGate}{#if d.answer_from?.context}<span class="muted"> · why: {d.answer_from.context}</span>{:else}<span class="chip warning">no reason recorded</span>{/if}{/if}
    </p>
  {/if}
</article>

<style>
  /* The ask card sits inside the decision's own frame: one border, not two. */
  .decision > :global(.card) {
    padding: 4px 0 2px;
    border: 0;
    background: transparent;
  }
  .decision {
    display: grid;
    gap: 4px;
    padding: 8px 8px 6px 10px;
    border: 1px solid var(--divider);
    border-radius: var(--radius);
    background: var(--card);
    font-size: var(--text-sm);
  }
  header,
  footer {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    font-size: var(--text-xs);
  }
  header .chip {
    height: 18px;
    font-size: 10px;
  }
  .tag {
    color: var(--muted);
    font-weight: 600;
  }
  .work {
    color: var(--muted);
  }
  .spacer {
    flex: 1;
  }
  p {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .what {
    font-size: var(--text-md);
    font-weight: 600;
    line-height: 1.35;
  }
  .ask {
    min-width: 0;
    font-size: var(--text-sm);
  }
  .reply {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    align-items: center;
    margin-top: 2px;
  }
  .reply .input {
    flex: 1 1 120px;
    min-width: 0;
    min-height: 26px;
    padding: 2px 8px;
    border-radius: var(--radius);
    font-size: var(--text-sm);
  }
  .opt {
    min-height: 26px;
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: transparent;
    font-size: var(--text-sm);
    font-weight: 600;
    cursor: pointer;
  }
  .opt:hover {
    background: var(--hover);
  }
  @media (pointer: coarse) {
    .opt {
      min-height: 44px;
      padding: 0 12px;
    }
  }
  .opt:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .opt[aria-pressed='true'] {
    background: var(--soft);
    border-color: transparent;
    color: var(--soft-ink);
  }
  .unblocks {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .text {
    border: 0;
    background: none;
    padding: 2px 4px;
    border-radius: 4px;
    color: var(--muted);
    font-size: var(--text-xs);
    font-weight: 600;
    cursor: pointer;
    white-space: nowrap;
  }
  .text:hover {
    background: var(--hover);
    color: var(--fg);
  }
  .text.danger {
    color: var(--critical-ink);
  }
  .text:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .answer {
    font-size: var(--text-sm);
  }
</style>
